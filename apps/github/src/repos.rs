//! Direct repository access: collaborators and their invitations. Access
//! through teams or the organization's base permission isn't listed.

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use wayfold_connector::{
    AccountRef, Code, Error, Grant, GrantResponse, GrantState, Outcome, ResourceRef, Result, RevokeResponse, escape,
};

use crate::org::user_ref;
use crate::{Connection, User, lower};

#[derive(Deserialize)]
struct Repository {
    name: String,
    owner: Owner,
}

#[derive(Deserialize)]
struct Owner {
    login: String,
}

#[derive(Deserialize)]
struct Collaborator {
    id: u64,
    login: String,
    role_name: String,
}

#[derive(Deserialize)]
struct RepoInvitation {
    id: u64,

    #[serde(default)]
    invitee: Option<User>,

    permissions: String,
}

/// A repository level as requests name it.
fn permission(level: &str) -> &str {
    match level {
        "read" => "pull",
        "write" => "push",
        other => other,
    }
}

/// One account's direct access to one repository, as GitHub has it now.
struct RepoState {
    repo: ResourceRef,
    login: String,
    collaborator: Option<Collaborator>,
    invitation: Option<RepoInvitation>,
}

impl RepoState {
    fn observed(&self) -> Option<Grant> {
        if let Some(c) = &self.collaborator {
            let user = User {
                id: c.id,
                login: c.login.clone(),
            };

            return Some(self.grant(user_ref(&user, None), &c.role_name, GrantState::Active));
        }

        let inv = self.invitation.as_ref()?;

        let account = match &inv.invitee {
            Some(user) => user_ref(user, None),
            None => AccountRef {
                handle: self.login.clone(),
                ..Default::default()
            },
        };

        Some(self.grant(account, &inv.permissions, GrantState::Pending))
    }

    fn grant(&self, account: AccountRef, role: &str, state: GrantState) -> Grant {
        Grant {
            account: Some(account),
            resource: Some(self.repo.clone()),
            role: role.to_string(),
            state: state as i32,
            ..Default::default()
        }
    }
}

impl Connection<'_> {
    fn resolve_repo(&self, resource: &ResourceRef) -> Result<ResourceRef> {
        let name = resource.external_id.rsplit('/').next().unwrap_or_default();
        let found: Option<Repository> = self.api.find(&self.repo_url(name, ""), &[])?;

        let Some(repo) = found.filter(|r| lower(&r.owner.login) == lower(&self.org)) else {
            let message = format!(
                "No repository {} in GitHub organization {}",
                resource.external_id, self.org
            );

            return Err(Error::new(Code::NotFound, message));
        };

        Ok(ResourceRef {
            kind: "repository".into(),
            external_id: repo.name.clone(),
            name: repo.name,
        })
    }

    fn repo_state(&self, grant: &Grant, doing: &str) -> Result<RepoState> {
        let repo = self.resolve_repo(&grant.resource.clone().unwrap_or_default())?;
        let login = self.require_login(&grant.account.clone().unwrap_or_default(), doing)?;
        let same = |l: &str| lower(l) == lower(&login);

        let collaborators = self.repo_url(&repo.external_id, "/collaborators");
        let collaborator = self.find_in_pages(&collaborators, &[("affiliation", "direct")], |c: &Collaborator| {
            same(&c.login)
        })?;

        let mut invitation = None;

        if collaborator.is_none() {
            let invitations = self.repo_url(&repo.external_id, "/invitations");

            invitation = self.find_in_pages(&invitations, &[], |i: &RepoInvitation| {
                i.invitee.as_ref().is_some_and(|u| same(&u.login))
            })?;
        }

        Ok(RepoState {
            repo,
            login,
            collaborator,
            invitation,
        })
    }

    pub(crate) fn grant_repo(&self, want: &Grant) -> Result<GrantResponse> {
        let s = self.repo_state(want, "Giving repository access")?;

        if let Some(observed) = s.observed()
            && observed.role == want.role
        {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(observed),
            });
        }

        if s.invitation.is_some() {
            return self.change_repo_invitation(&s, want);
        }

        // 201 with an invitation for someone outside the organization; 204
        // when they're added at once.
        let url = self.repo_url(&s.repo.external_id, &format!("/collaborators/{}", escape(&s.login)));
        let answer: Option<Value> = self.api.put(&url, &json!({ "permission": permission(&want.role) }))?;
        let invited = answer.is_some_and(|v| serde_json::from_value::<RepoInvitation>(v).is_ok());

        let fields = [
            ("repository", s.repo.external_id.as_str()),
            ("login", s.login.as_str()),
            ("role", want.role.as_str()),
            ("invited", if invited { "true" } else { "false" }),
        ];

        self.ctx.log.info("gave repository access", &fields);

        let (outcome, state) = if invited {
            (Outcome::PendingAccept, GrantState::Pending)
        } else {
            (Outcome::Applied, GrantState::Active)
        };

        let account = AccountRef {
            handle: s.login.clone(),
            ..want.account.clone().unwrap_or_default()
        };

        Ok(GrantResponse {
            outcome: outcome as i32,
            grant: Some(s.grant(account, &want.role, state)),
        })
    }

    fn change_repo_invitation(&self, s: &RepoState, want: &Grant) -> Result<GrantResponse> {
        let Some(inv) = &s.invitation else {
            return Err(Error::new(Code::Upstream, "no invitation to change"));
        };

        let url = self.repo_url(&s.repo.external_id, &format!("/invitations/{}", inv.id));
        let _: IgnoredAny = self.api.patch(&url, &json!({ "permissions": want.role }))?;

        let fields = [
            ("repository", s.repo.external_id.as_str()),
            ("login", s.login.as_str()),
            ("role", want.role.as_str()),
        ];

        self.ctx.log.info("changed repository invitation", &fields);

        let mut grant = s.observed().unwrap_or_default();
        grant.role = want.role.clone();

        Ok(GrantResponse {
            outcome: Outcome::PendingAccept as i32,
            grant: Some(grant),
        })
    }

    pub(crate) fn revoke_repo(&self, grant: &Grant) -> Result<RevokeResponse> {
        let s = self.repo_state(grant, "Removing repository access")?;
        let repo = &s.repo.external_id;

        if s.collaborator.is_some() {
            self.api
                .delete(&self.repo_url(repo, &format!("/collaborators/{}", escape(&s.login))))?;
            self.ctx
                .log
                .info("removed collaborator", &[("repository", repo), ("login", &s.login)]);

            return Ok(RevokeResponse {
                outcome: Outcome::Applied as i32,
            });
        }

        if let Some(inv) = &s.invitation {
            self.api
                .delete(&self.repo_url(repo, &format!("/invitations/{}", inv.id)))?;
            self.ctx.log.info(
                "cancelled repository invitation",
                &[("repository", repo), ("login", &s.login)],
            );

            return Ok(RevokeResponse {
                outcome: Outcome::Applied as i32,
            });
        }

        Ok(RevokeResponse {
            outcome: Outcome::NoChange as i32,
        })
    }

    pub(crate) fn observe_repo(&self, want: &Grant) -> Result<Option<Grant>> {
        Ok(self.repo_state(want, "Checking repository access")?.observed())
    }
}
