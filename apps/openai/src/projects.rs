//! Project membership. Only organization members can be in a project.

use serde_json::json;
use wayfold_connector::{Code, Error, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape};

use crate::{Api, PROJECT_ROLES, ProjectUser, check, project_resource, user_ref};

impl Api<'_> {
    fn project_users_url(&self, project_id: &str) -> String {
        self.url(&format!("/organization/projects/{}/users", escape(project_id)))
    }

    fn project_user_url(&self, project_id: &str, user_id: &str) -> String {
        format!("{}/{}", self.project_users_url(project_id), escape(user_id))
    }

    fn project_user(&self, project_id: &str, user_id: &str) -> Result<Option<ProjectUser>> {
        self.ctx.http.find(&self.project_user_url(project_id, user_id), &[])
    }

    pub(crate) fn grant_project(&self, want: &Grant) -> Result<GrantResponse> {
        check(PROJECT_ROLES, &want.role, "Project")?;

        let account = want.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            let who = if account.email.is_empty() {
                "This person"
            } else {
                &account.email
            };

            let message = format!("{who} isn't in the OpenAI organization yet");
            let hint =
                "Give them organization access first; project access works once they've accepted the invitation.";

            return Err(Error::new(Code::NotFound, message).with_hint(hint));
        };

        let resource = want.resource.clone().unwrap_or_default();
        let pid = resource.external_id.as_str();
        let name = Some(resource.name.as_str()).filter(|n| !n.is_empty());

        let grant = Grant {
            account: Some(user_ref(&user.id, Some(&user.email))),
            resource: Some(project_resource(pid, name)),
            role: want.role.clone(),
            state: GrantState::Active as i32,
            ..Default::default()
        };

        let existing = self.project_user(pid, &user.id)?;

        if existing.as_ref().is_some_and(|pu| pu.role == want.role) {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(grant),
            });
        }

        if existing.is_some() {
            let body = json!({ "role": want.role });
            let _: ProjectUser = self.ctx.http.post(&self.project_user_url(pid, &user.id), &body)?;

            self.ctx.log.info(
                "changed project role",
                &[("user_id", &user.id), ("project_id", pid), ("role", &want.role)],
            );

            return Ok(GrantResponse {
                outcome: Outcome::Applied as i32,
                grant: Some(grant),
            });
        }

        let body = json!({ "user_id": user.id, "role": want.role });
        let _: ProjectUser = self.ctx.http.post(&self.project_users_url(pid), &body)?;

        self.ctx.log.info(
            "added to project",
            &[("user_id", &user.id), ("project_id", pid), ("role", &want.role)],
        );

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(grant),
        })
    }

    pub(crate) fn revoke_project(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        };

        let pid = grant
            .resource
            .as_ref()
            .map(|r| r.external_id.as_str())
            .unwrap_or_default();

        if self.project_user(pid, &user.id)?.is_none() {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        }

        self.ctx.http.delete(&self.project_user_url(pid, &user.id))?;
        self.ctx
            .log
            .info("removed from project", &[("user_id", &user.id), ("project_id", pid)]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    /// What OpenAI reports for this person in the project, if anything.
    pub(crate) fn observe_project(&self, grant: &Grant) -> Result<Option<Grant>> {
        let account = grant.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            return Ok(None);
        };

        let pid = grant
            .resource
            .as_ref()
            .map(|r| r.external_id.as_str())
            .unwrap_or_default();

        let Some(pu) = self.project_user(pid, &user.id)? else {
            return Ok(None);
        };

        Ok(Some(Grant {
            account: Some(user_ref(&user.id, Some(&user.email))),
            resource: grant.resource.clone(),
            role: pu.role,
            state: GrantState::Active as i32,
            ..Default::default()
        }))
    }
}
