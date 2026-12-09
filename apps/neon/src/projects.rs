use std::sync::LazyLock;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Expectation, Grant, GrantResponse, GrantState, GrantsPage, Outcome, ResourceRef, Result,
    RevokeResponse, VerifyResponse, encode_cursor, escape, same_email,
};

use crate::{Connection, PROJECT_LEVEL, with_key_hint};

/// Neon project ids look like "small-sound-12345678"; anything else is a name.
static PROJECT_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z]+-[a-z]+-\d{8}$").unwrap());

#[derive(Clone, Deserialize)]
struct Permission {
    id: String,
    granted_to_email: String,

    #[serde(default)]
    revoked_at: Option<String>,
}

#[derive(Deserialize)]
struct Permissions {
    project_permissions: Vec<Permission>,
}

#[derive(Deserialize)]
struct ProjectsPage {
    projects: Vec<Project>,

    #[serde(default)]
    pagination: Option<Pagination>,

    /// Projects Neon knows of but couldn't read in time.
    #[serde(default)]
    unavailable_project_ids: Vec<String>,
}

#[derive(Deserialize)]
struct Pagination {
    cursor: String,
}

/// An organization member's access to one project, from the per-project
/// roles API.
#[derive(Deserialize)]
struct ProjectMember {
    member_id: String,

    #[serde(default)]
    email: String,

    #[serde(default)]
    project_role: Option<String>,

    #[serde(default)]
    explicit_project_permission: Option<String>,

    /// explicit, org_role_default, org_admin_override or unassigned.
    #[serde(default)]
    grant_source: String,
}

#[derive(Deserialize)]
struct ProjectMembers {
    project_members: Vec<ProjectMember>,

    #[serde(default)]
    pagination: Option<MembersPagination>,
}

#[derive(Deserialize)]
struct MembersPagination {
    #[serde(default)]
    next: Option<String>,
}

/// Projects read per call. Each one costs two requests (its members' roles
/// and its shares), so a call makes at most 51.
const PROJECTS_PER_PAGE: usize = 25;

/// Where list_grants is. Without `projects` it's in the organization's
/// members (the members cursor); with it, in the projects.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct GrantsCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<ProjectsCursor>,
}

/// Neon's cursor for the next page of projects, and the ones already seen.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct ProjectsCursor {
    #[serde(default)]
    cursor: String,

    #[serde(default)]
    seen: Vec<String>,

    /// The key isn't a person's: Neon shows per-project roles only to a
    /// personal key, so the rest of the projects aren't asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    organization_key: bool,
}

#[derive(Deserialize)]
struct Project {
    id: String,
    name: String,
}

/// Neon's answer to an organization API key asking for per-project roles:
/// 404, "Project permissions can only be managed by user-backed requests."
fn needs_user_key(err: &Error) -> bool {
    let body = err
        .body
        .as_ref()
        .and_then(|b| b.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or_default();

    USER_BACKED.is_match(body) || USER_BACKED.is_match(&err.message)
}

static USER_BACKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)user-backed").unwrap());

fn share_grant(project: &ResourceRef, p: &Permission) -> Grant {
    Grant {
        account: Some(AccountRef {
            external_id: p.id.clone(),
            email: p.granted_to_email.clone(),
            handle: String::new(),
        }),
        resource: Some(project.clone()),
        role: PROJECT_LEVEL.into(),
        state: GrantState::Active as i32,
        expires_at: None,
    }
}

impl Connection<'_> {
    /// One page of the organization's projects, with each one's shares
    /// (revoked ones left out). A page shorter than asked for is the last.
    pub(crate) fn project_grants(&self, mut state: ProjectsCursor) -> Result<GrantsPage> {
        let limit = PROJECTS_PER_PAGE.to_string();
        let mut query = vec![("org_id", self.org_id.as_str()), ("limit", limit.as_str())];

        if !state.cursor.is_empty() {
            query.push(("cursor", state.cursor.as_str()));
        }

        let page: ProjectsPage = self.ctx.http.get(&self.url("/projects"), &query)?;

        if !page.unavailable_project_ids.is_empty() {
            self.ctx.log.warn(
                "Neon couldn't read some projects in time; their shares are missing",
                &[("project_ids", &page.unavailable_project_ids.join(","))],
            );
        }

        let mut grants = Vec::new();

        for project in &page.projects {
            let resource = ResourceRef {
                kind: "project".into(),
                external_id: project.id.clone(),
                name: project.name.clone(),
            };

            if !state.organization_key {
                match self.explicit_roles(&resource)? {
                    Some(roles) => grants.extend(roles),
                    None => {
                        state.organization_key = true;

                        self.ctx.log.warn(
                            "per-project roles are missing: Neon shows them only to a personal API key, and this is an organization API key. Use a personal API key of an organization admin.",
                            &[],
                        );
                    }
                }
            }

            let all: Permissions = self.ctx.http.get(&self.permissions_url(&resource), &[])?;

            for p in all.project_permissions.iter().filter(|p| p.revoked_at.is_none()) {
                grants.push(share_grant(&resource, p));
            }
        }

        let next = page.pagination.map(|p| p.cursor).unwrap_or_default();

        if page.projects.len() < PROJECTS_PER_PAGE || next.is_empty() {
            return Ok(GrantsPage {
                grants,
                next_cursor: Vec::new(),
            });
        }

        if state.seen.contains(&next) {
            return Err(Error::new(
                Code::Upstream,
                "Neon returned the same projects cursor twice",
            ));
        }

        state.seen.push(next.clone());
        state.cursor = next;

        Ok(GrantsPage {
            grants,
            next_cursor: encode_cursor(&GrantsCursor { projects: Some(state) })?,
        })
    }

    /// Roles granted on the project itself to organization members. Access
    /// that comes with an organization role (grant_source org_role_default
    /// or org_admin_override) is left out: the manifest's `inherits` says
    /// which roles reach every project. Neon answers 404 when the
    /// organization doesn't have per-project roles; then there are none.
    /// It also answers 404 to an organization API key ("can only be managed
    /// by user-backed requests"); then this returns None.
    fn explicit_roles(&self, project: &ResourceRef) -> Result<Option<Vec<Grant>>> {
        let url = self.url(&format!("/projects/{}/members", escape(&project.external_id)));
        let mut grants = Vec::new();
        let mut cursor = String::new();
        let mut seen: Vec<String> = Vec::new();

        loop {
            let mut query = vec![("limit", "500")];

            if !cursor.is_empty() {
                query.push(("cursor", cursor.as_str()));
            }

            let page: ProjectMembers = match self.ctx.http.get(&url, &query) {
                Ok(page) => page,
                Err(err) if err.status == Some(404) && needs_user_key(&err) => return Ok(None),
                Err(err) if err.status == Some(404) => {
                    self.ctx.log.info(
                        "no per-project roles (Neon answered 404)",
                        &[("project_id", &project.external_id)],
                    );

                    return Ok(Some(grants));
                }
                Err(err) => return Err(err),
            };

            self.log_sources(project, &page.project_members);

            for m in page.project_members.iter().filter(|m| m.grant_source == "explicit") {
                let role = m.explicit_project_permission.clone().or_else(|| m.project_role.clone());

                let Some(role) = role else {
                    continue;
                };

                grants.push(Grant {
                    account: Some(AccountRef {
                        external_id: m.member_id.clone(),
                        email: m.email.clone(),
                        handle: String::new(),
                    }),
                    resource: Some(project.clone()),
                    role: role.to_lowercase(),
                    state: GrantState::Active as i32,
                    expires_at: None,
                });
            }

            let next = page.pagination.and_then(|p| p.next).unwrap_or_default();

            if next.is_empty() {
                return Ok(Some(grants));
            }

            if seen.contains(&next) {
                return Err(Error::new(
                    Code::Upstream,
                    "Neon returned the same project members cursor twice",
                ));
            }

            seen.push(next.clone());
            cursor = next;
        }
    }

    /// For --debug: how each member reaches the project, so a missing
    /// project role can be told from one Neon didn't report.
    fn log_sources(&self, project: &ResourceRef, members: &[ProjectMember]) {
        let mut counts: Vec<(String, usize)> = Vec::new();

        for m in members {
            let source = if m.grant_source.is_empty() {
                "none"
            } else {
                m.grant_source.as_str()
            };

            match counts.iter_mut().find(|(s, _)| s == source) {
                Some((_, n)) => *n += 1,
                None => counts.push((source.to_string(), 1)),
            }
        }

        let sources: Vec<String> = counts.iter().map(|(s, n)| format!("{s}:{n}")).collect();

        self.ctx.log.info(
            "project members",
            &[
                ("project_id", &project.external_id),
                ("members", &members.len().to_string()),
                ("grant_sources", &sources.join(",")),
            ],
        );
    }

    /// The project a grant names, by id or by name, in this connection's
    /// organization.
    fn resolve_project(&self, resource: &ResourceRef) -> Result<ResourceRef> {
        if PROJECT_ID.is_match(&resource.external_id) {
            return Ok(resource.clone());
        }

        let query = [
            ("org_id", self.org_id.as_str()),
            ("search", resource.external_id.as_str()),
            ("limit", "100"),
        ];
        let page: ProjectsPage = self.ctx.http.get(&self.url("/projects"), &query)?;

        let found: Vec<&Project> = page
            .projects
            .iter()
            .filter(|p| p.name == resource.external_id)
            .collect();

        match found.as_slice() {
            [project] => Ok(ResourceRef {
                kind: "project".into(),
                external_id: project.id.clone(),
                name: project.name.clone(),
            }),

            [] => {
                let message = format!(
                    "No Neon project named {} in organization {}",
                    resource.external_id, self.org_id
                );

                Err(Error::new(Code::NotFound, message))
            }

            several => {
                let message = format!(
                    "{} Neon projects are named {}; use the project id",
                    several.len(),
                    resource.external_id
                );

                Err(Error::new(Code::NotFound, message))
            }
        }
    }

    fn permissions_url(&self, project: &ResourceRef) -> String {
        self.url(&format!("/projects/{}/permissions", escape(&project.external_id)))
    }

    /// The account's share of a project, ignoring revoked ones.
    fn share_for(&self, project: &ResourceRef, account: &AccountRef) -> Result<Option<Permission>> {
        let all: Permissions = self.ctx.http.get(&self.permissions_url(project), &[])?;

        if account.email.is_empty() {
            return Ok(None);
        }

        let found = all
            .project_permissions
            .into_iter()
            .filter(|p| p.revoked_at.is_none())
            .find(|p| same_email(&p.granted_to_email, &account.email));

        Ok(found)
    }

    pub(crate) fn share_project(&self, want: &Grant) -> Result<GrantResponse> {
        if want.role != PROJECT_LEVEL {
            return Err(Error::new(
                Code::InvalidRequest,
                format!("Neon projects have one access level: {PROJECT_LEVEL}"),
            ));
        }

        let account = want.account.clone().unwrap_or_default();

        if account.email.is_empty() {
            return Err(Error::new(
                Code::InvalidRequest,
                "Sharing a Neon project needs an email address",
            ));
        }

        let project = self.resolve_project(&want.resource.clone().unwrap_or_default())?;

        if let Some(existing) = self.share_for(&project, &account)? {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(share_grant(&project, &existing)),
            });
        }

        let granted: Permission = self
            .ctx
            .http
            .post(&self.permissions_url(&project), &json!({ "email": account.email }))
            .map_err(with_key_hint)?;

        self.ctx.log.info(
            "shared project",
            &[("project_id", &project.external_id), ("permission_id", &granted.id)],
        );

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(share_grant(&project, &granted)),
        })
    }

    pub(crate) fn unshare_project(&self, grant: &Grant) -> Result<RevokeResponse> {
        let project = self.resolve_project(&grant.resource.clone().unwrap_or_default())?;
        let account = grant.account.clone().unwrap_or_default();

        let Some(existing) = self.share_for(&project, &account)? else {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        };

        let url = format!("{}/{}", self.permissions_url(&project), escape(&existing.id));

        self.ctx.http.delete(&url).map_err(with_key_hint)?;
        self.ctx.log.info(
            "unshared project",
            &[("project_id", &project.external_id), ("permission_id", &existing.id)],
        );

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    pub(crate) fn verify_project(&self, grant: &Grant, expectation: Expectation) -> Result<VerifyResponse> {
        let project = self.resolve_project(&grant.resource.clone().unwrap_or_default())?;
        let existing = self.share_for(&project, &grant.account.clone().unwrap_or_default())?;

        let matches = match expectation {
            Expectation::Present => existing.is_some(),
            _ => existing.is_none(),
        };

        Ok(VerifyResponse {
            matches,
            observed: existing.map(|p| share_grant(&project, &p)),
        })
    }
}
