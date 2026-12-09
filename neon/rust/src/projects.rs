use std::sync::LazyLock;

use regex_lite::Regex;
use serde::Deserialize;
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Expectation, Grant, GrantResponse, GrantState, Outcome, ResourceRef, Result,
    RevokeResponse, VerifyResponse, escape, same_email,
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
}

#[derive(Deserialize)]
struct Project {
    id: String,
    name: String,
}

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
