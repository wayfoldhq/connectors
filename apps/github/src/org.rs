//! Organization membership and invitations.

use serde::Deserialize;
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Expectation, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape,
};

use crate::emails::Emails;
use crate::{Connection, INVITATION, LINK_HINT, User, lower};

#[derive(Deserialize)]
pub(crate) struct OrgMembership {
    state: String,
    role: String,

    #[serde(default)]
    user: Option<User>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct OrgInvitation {
    pub(crate) id: u64,

    #[serde(default)]
    pub(crate) login: Option<String>,

    #[serde(default)]
    pub(crate) email: Option<String>,

    pub(crate) role: String,
}

#[derive(Deserialize)]
struct FailedInvitation {
    id: u64,

    #[serde(default)]
    email: Option<String>,
}

/// An invitation's role as Wayfold names it; `None` for invitations that
/// aren't membership (billing managers, for one).
pub(crate) fn invitation_role(role: &str) -> Option<&'static str> {
    match role {
        "admin" => Some("admin"),
        "direct_member" | "reinstate" => Some("member"),
        _ => None,
    }
}

/// The invitation id in an account Wayfold named after its invitation.
fn invitation_id(account: &AccountRef) -> Option<u64> {
    account.external_id.strip_prefix(INVITATION)?.parse().ok()
}

pub(crate) fn user_ref(user: &User, emails: Option<&Emails>) -> AccountRef {
    AccountRef {
        external_id: user.id.to_string(),
        email: emails.map(|e| e.email_of(&user.login)).unwrap_or_default(),
        handle: user.login.clone(),
    }
}

fn state(github_state: &str) -> i32 {
    if github_state == "pending" {
        return GrantState::Pending as i32;
    }

    GrantState::Active as i32
}

fn outcome(github_state: &str) -> i32 {
    if github_state == "pending" {
        return Outcome::PendingAccept as i32;
    }

    Outcome::Applied as i32
}

impl Connection<'_> {
    pub(crate) fn membership_grant(&self, login: &str, m: &OrgMembership) -> Grant {
        let account = match &m.user {
            Some(user) => user_ref(user, None),
            None => AccountRef {
                handle: login.to_string(),
                ..Default::default()
            },
        };

        Grant {
            account: Some(account),
            resource: Some(self.organization()),
            role: m.role.clone(),
            state: state(&m.state),
            ..Default::default()
        }
    }

    pub(crate) fn invitation_grant(&self, inv: &OrgInvitation, role: &str) -> Grant {
        let email = inv.email.clone().unwrap_or_default();

        let account = match &inv.login {
            Some(login) => AccountRef {
                handle: login.clone(),
                email,
                ..Default::default()
            },
            None => AccountRef {
                external_id: format!("{INVITATION}{}", inv.id),
                email,
                ..Default::default()
            },
        };

        Grant {
            account: Some(account),
            resource: Some(self.organization()),
            role: role.to_string(),
            state: GrantState::Pending as i32,
            ..Default::default()
        }
    }

    fn membership_url(&self, login: &str) -> String {
        self.org_url(&format!("/memberships/{}", escape(login)))
    }

    fn membership(&self, login: &str) -> Result<Option<OrgMembership>> {
        self.api.find(&self.membership_url(login), &[])
    }

    pub(crate) fn invitations(&self) -> Result<Vec<OrgInvitation>> {
        self.all_pages(&self.org_url("/invitations"), &[])
    }

    /// The pending invitation for an account known by invitation id or email.
    fn invitation_for(&self, account: &AccountRef) -> Result<Option<OrgInvitation>> {
        let id = invitation_id(account);
        let email = lower(&account.email);

        let found = self.invitations()?.into_iter().find(|inv| {
            let same_id = Some(inv.id) == id;
            let same_email = !email.is_empty() && inv.email.as_deref().is_some_and(|e| lower(e) == email);

            same_id || same_email
        });

        Ok(found)
    }

    fn check_our_org(&self, grant: &Grant) -> Result<()> {
        let resource = grant.resource.clone().unwrap_or_default();

        if lower(&resource.external_id) == lower(&self.org) {
            return Ok(());
        }

        let message = format!(
            "This connection manages organization {}, not {}",
            self.org, resource.external_id
        );

        Err(Error::new(Code::InvalidRequest, message))
    }

    pub(crate) fn grant_org(&self, want: &Grant) -> Result<GrantResponse> {
        self.check_our_org(want)?;

        let account = want.account.clone().unwrap_or_default();

        if let Some(login) = self.login_of(&account)? {
            return self.set_membership(&login, &want.role);
        }

        if account.email.is_empty() {
            let message = "Inviting to GitHub needs a GitHub username or an email address";

            return Err(Error::new(Code::InvalidRequest, message));
        }

        self.invite_by_email(&account.email, &want.role)
    }

    /// Adds a role, or invites someone who isn't a member yet.
    fn set_membership(&self, login: &str, role: &str) -> Result<GrantResponse> {
        let current = self.membership(login)?;

        if let Some(current) = &current
            && current.role == role
        {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(self.membership_grant(login, current)),
            });
        }

        let updated: OrgMembership = self.api.put(&self.membership_url(login), &json!({ "role": role }))?;

        let message = if current.is_some() {
            "changed member role"
        } else {
            "invited member"
        };
        let fields = [
            ("login", login),
            ("role", updated.role.as_str()),
            ("state", updated.state.as_str()),
        ];

        self.ctx.log.info(message, &fields);

        Ok(GrantResponse {
            outcome: outcome(&updated.state),
            grant: Some(self.membership_grant(login, &updated)),
        })
    }

    fn invite_by_email(&self, email: &str, role: &str) -> Result<GrantResponse> {
        let account = AccountRef {
            email: email.to_string(),
            ..Default::default()
        };

        if let Some(pending) = self.invitation_for(&account)? {
            return self.already_invited(email, role, &pending);
        }

        let github_role = if role == "admin" { "admin" } else { "direct_member" };
        let body = json!({ "email": email, "role": github_role });

        let sent: OrgInvitation = self
            .api
            .post(&self.org_url("/invitations"), &body)
            .map_err(already_a_member)?;

        let id = sent.id.to_string();

        self.ctx
            .log
            .info("invited by email", &[("invitation_id", &id), ("role", &sent.role)]);

        Ok(GrantResponse {
            outcome: Outcome::PendingAccept as i32,
            grant: Some(self.invitation_grant(&sent, role)),
        })
    }

    fn already_invited(&self, email: &str, role: &str, pending: &OrgInvitation) -> Result<GrantResponse> {
        if invitation_role(&pending.role) == Some(role) {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(self.invitation_grant(pending, role)),
            });
        }

        let message = format!("{email} already has a pending invitation as {}", pending.role);
        let hint = "Cancel the invitation on GitHub, or wait until it's accepted and then change the role.";

        Err(Error::new(Code::Conflict, message).with_hint(hint))
    }

    pub(crate) fn revoke_org(&self, grant: &Grant) -> Result<RevokeResponse> {
        self.check_our_org(grant)?;

        let account = grant.account.clone().unwrap_or_default();

        if let Some(login) = self.login_of(&account)? {
            return self.remove_member(&login);
        }

        if let Some(pending) = self.invitation_for(&account)? {
            let id = pending.id.to_string();

            self.api.delete(&self.org_url(&format!("/invitations/{id}")))?;
            self.ctx.log.info("cancelled invitation", &[("invitation_id", &id)]);

            return Ok(RevokeResponse {
                outcome: Outcome::Applied as i32,
            });
        }

        let who = if account.email.is_empty() {
            "theirs"
        } else {
            &account.email
        };
        let message =
            format!("GitHub doesn't show members' email addresses, so Wayfold can't tell which account is {who}");

        Err(Error::new(Code::Unsupported, message).with_hint(LINK_HINT))
    }

    /// Removes a member, or cancels their invitation.
    fn remove_member(&self, login: &str) -> Result<RevokeResponse> {
        if self.membership(login)?.is_none() {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        }

        self.api.delete(&self.membership_url(login))?;
        self.ctx.log.info("removed member", &[("login", login)]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    pub(crate) fn observe_org(&self, want: &Grant, expectation: Expectation) -> Result<Option<Grant>> {
        self.check_our_org(want)?;

        let account = want.account.clone().unwrap_or_default();

        if let Some(login) = self.login_of(&account)? {
            let current = self.membership(&login)?;

            return Ok(current.map(|m| self.membership_grant(&login, &m)));
        }

        if let Some(pending) = self.invitation_for(&account)? {
            let role = invitation_role(&pending.role).unwrap_or(&pending.role);

            return Ok(Some(self.invitation_grant(&pending, role)));
        }

        if expectation != Expectation::Present {
            return Ok(None);
        }

        self.accepted_invitation(want, &account)
    }

    /// An email invitation that's gone and didn't fail (expire) was accepted,
    /// by an account GitHub doesn't name. GitHub can't tell that apart from
    /// an invitation an owner cancelled.
    fn accepted_invitation(&self, want: &Grant, account: &AccountRef) -> Result<Option<Grant>> {
        let id = invitation_id(account);
        let email = lower(&account.email);

        if id.is_none() && email.is_empty() {
            return Ok(None);
        }

        let failed: Vec<FailedInvitation> = self.all_pages(&self.org_url("/failed_invitations"), &[])?;

        let did_fail = failed.iter().any(|f| {
            let same_id = Some(f.id) == id;
            let same_email = !email.is_empty() && f.email.as_deref().is_some_and(|e| lower(e) == email);

            same_id || same_email
        });

        if did_fail {
            return Ok(None);
        }

        let accepted = Grant {
            account: Some(AccountRef {
                email: account.email.clone(),
                ..Default::default()
            }),
            resource: want.resource.clone(),
            role: want.role.clone(),
            state: GrantState::Active as i32,
            ..Default::default()
        };

        Ok(Some(accepted))
    }
}

/// GitHub refuses an email that already belongs to a member, with a 422.
fn already_a_member(err: Error) -> Error {
    if err.status != Some(422) {
        return err;
    }

    let hint = format!("They may already be in the organization. {LINK_HINT}");

    Error::new(Code::InvalidRequest, err.message).with_hint(hint)
}
