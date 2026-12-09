//! Workspace membership and invitations.

use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape,
};

use crate::{Api, Invite, ROLES, User, by_email, email_of, lower, scim_managed, user_ref};

impl Api<'_> {
    pub(crate) fn member_grant(&self, user: &User, role: &str) -> Grant {
        Grant {
            account: Some(user_ref(user)),
            resource: Some(self.workspace()),
            role: role.to_string(),
            state: GrantState::Active as i32,
            ..Default::default()
        }
    }

    pub(crate) fn invite_grant(&self, id: &str, email: &str, role: &str) -> Grant {
        Grant {
            account: Some(AccountRef {
                external_id: id.to_string(),
                email: email.to_string(),
                ..Default::default()
            }),
            resource: Some(self.workspace()),
            role: role.to_string(),
            state: GrantState::Pending as i32,
            ..Default::default()
        }
    }

    /// The member, found by the grant's email, or by its user id when it has
    /// no email.
    fn member_for(&self, account: &AccountRef) -> Result<(Option<User>, String)> {
        let email = lower(&account.email);

        let user = if email.is_empty() {
            self.find_user(account)?
        } else {
            self.find_user(&by_email(&email))?
        };

        Ok((user, email))
    }

    /// An existing member: set their role if it differs.
    fn set_role(&self, user: &User, role: &str) -> Result<GrantResponse> {
        let grant = self.member_grant(user, role);

        if user.role == role {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(grant),
            });
        }

        let url = self.url(&format!("/users/{}", escape(&user.id)));
        let _: User = scim_managed(self.ctx.http.post(&url, &json!({ "role": role })))?;

        self.ctx
            .log
            .info("changed role", &[("user_id", &user.id), ("role", role)]);

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(grant),
        })
    }

    /// A pending invitation is fine if it already has the role; it can't be
    /// changed.
    fn pending_invite_result(&self, email: &str, invite: &Invite, role: &str) -> Result<GrantResponse> {
        if invite.role != role {
            let message = format!("{email} already has a pending invitation as {}", invite.role);

            return Err(Error::new(Code::Conflict, message).with_hint("Revoke the invitation and grant again."));
        }

        Ok(GrantResponse {
            outcome: Outcome::NoChange as i32,
            grant: Some(self.invite_grant(&invite.id, email, &invite.role)),
        })
    }

    pub(crate) fn grant_workspace(&self, want: &Grant) -> Result<GrantResponse> {
        if !ROLES.contains(&want.role.as_str()) {
            let message = format!("Workspace role must be one of {}", ROLES.join(", "));

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let account = want.account.clone().unwrap_or_default();
        let email = email_of(&account)?;

        if let Some(user) = self.find_user(&by_email(&email))? {
            return self.set_role(&user, &want.role);
        }

        if let Some(invite) = self.find_pending_invite(&email)? {
            return self.pending_invite_result(&email, &invite, &want.role);
        }

        let body = json!({ "email": email, "role": want.role });
        let created: Invite = scim_managed(self.ctx.http.post(&self.url("/invites"), &body))?;

        self.ctx
            .log
            .info("invited", &[("invite_id", &created.id), ("role", &want.role)]);

        Ok(GrantResponse {
            outcome: Outcome::PendingAccept as i32,
            grant: Some(self.invite_grant(&created.id, &email, &want.role)),
        })
    }

    pub(crate) fn revoke_workspace(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();
        let (user, email) = self.member_for(&account)?;

        if let Some(user) = user {
            let url = self.url(&format!("/users/{}", escape(&user.id)));

            scim_managed(self.ctx.http.delete(&url))?;
            self.ctx.log.info("removed member", &[("user_id", &user.id)]);

            return Ok(RevokeResponse {
                outcome: Outcome::Applied as i32,
            });
        }

        if email.is_empty() {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        }

        let Some(invite) = self.find_pending_invite(&email)? else {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        };

        let url = self.url(&format!("/invites/{}", escape(&invite.id)));

        scim_managed(self.ctx.http.delete(&url))?;
        self.ctx.log.info("cancelled invitation", &[("invite_id", &invite.id)]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    /// What the API reports for this person in the workspace: member,
    /// pending invitation, or nothing.
    pub(crate) fn observe_workspace(&self, grant: &Grant) -> Result<Option<Grant>> {
        let account = grant.account.clone().unwrap_or_default();
        let (user, email) = self.member_for(&account)?;

        if let Some(user) = user {
            return Ok(Some(self.member_grant(&user, &user.role)));
        }

        if email.is_empty() {
            return Ok(None);
        }

        let invite = self.find_pending_invite(&email)?;

        Ok(invite.map(|i| self.invite_grant(&i.id, &email, &i.role)))
    }
}
