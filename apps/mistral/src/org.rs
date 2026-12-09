//! Organization membership: invite, change role, remove, cancel an
//! invitation.

use serde::Deserialize;
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Ctx, Error, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape,
};

use crate::{Invite, ROLES, User, email_of, find_invite, find_user, lower, org_resource, url, user_url};

#[derive(Deserialize)]
struct InviteResult {
    #[serde(default)]
    already_members: Option<Vec<String>>,

    #[serde(default)]
    invalid_emails: Option<Vec<String>>,
}

fn listed(emails: &Option<Vec<String>>, email: &str) -> bool {
    emails.iter().flatten().any(|e| lower(Some(e)) == email)
}

fn org_grant(account: AccountRef, role: &str, state: GrantState) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(org_resource()),
        role: role.into(),
        state: state as i32,
        expires_at: None,
    }
}

/// An existing member: set their role if it differs.
fn set_org_role(ctx: &Ctx, user: &User, role: &str) -> Result<GrantResponse> {
    let grant = org_grant(user.account(), role, GrantState::Active);

    if user.role() == role {
        return Ok(GrantResponse {
            outcome: Outcome::NoChange as i32,
            grant: Some(grant),
        });
    }

    let _: User = ctx
        .http
        .patch(&user_url(&user.uuid), &json!({ "role_names": [role] }))?;

    ctx.log
        .info("changed role", &[("user_uuid", &user.uuid), ("role", role)]);

    Ok(GrantResponse {
        outcome: Outcome::Applied as i32,
        grant: Some(grant),
    })
}

/// A pending invitation is fine if it already has the role; Mistral can't
/// change it.
fn pending_invite_result(email: &str, invite: &Invite, role: &str) -> Result<GrantResponse> {
    let current = invite.role();

    if current != role {
        let message = format!("{email} already has a pending invitation as {current}");

        return Err(Error::new(Code::Conflict, message)
            .with_hint("Revoke the invitation in Wayfold and grant again, or change the role after they accept."));
    }

    let account = AccountRef {
        external_id: invite.invite_uuid.clone(),
        email: email.into(),
        handle: String::new(),
    };

    Ok(GrantResponse {
        outcome: Outcome::NoChange as i32,
        grant: Some(org_grant(account, role, GrantState::Pending)),
    })
}

pub(crate) fn grant(ctx: &Ctx, want: &Grant) -> Result<GrantResponse> {
    if !ROLES.contains(&want.role.as_str()) {
        let message = format!("Organization role must be one of {}", ROLES.join(", "));

        return Err(Error::new(Code::InvalidRequest, message));
    }

    let email = email_of(&want.account.clone().unwrap_or_default())?;
    let by_email = AccountRef {
        email: email.clone(),
        ..Default::default()
    };

    if let Some(user) = find_user(ctx, &by_email)? {
        return set_org_role(ctx, &user, &want.role);
    }

    if let Some(invite) = find_invite(ctx, &email)? {
        return pending_invite_result(&email, &invite, &want.role);
    }

    let res: InviteResult = ctx.http.post(
        &url("/users-invite"),
        &json!({ "email": email, "role_names": [want.role] }),
    )?;

    if listed(&res.invalid_emails, &email) {
        return Err(Error::new(
            Code::InvalidRequest,
            format!("Mistral rejected {email} as invalid"),
        ));
    }

    if listed(&res.already_members, &email) {
        let message = format!("Mistral says {email} is already a member, but they weren't found");

        return Err(Error::new(Code::Conflict, message).with_hint("Retry; the member list may have been out of date."));
    }

    ctx.log.info("invited", &[("role", &want.role)]);

    let created = find_invite(ctx, &email)?;
    let account = AccountRef {
        external_id: created.map(|i| i.invite_uuid).unwrap_or_default(),
        email,
        handle: String::new(),
    };

    Ok(GrantResponse {
        outcome: Outcome::PendingAccept as i32,
        grant: Some(org_grant(account, &want.role, GrantState::Pending)),
    })
}

pub(crate) fn revoke(ctx: &Ctx, grant: &Grant) -> Result<RevokeResponse> {
    let account = grant.account.clone().unwrap_or_default();
    let email = lower(Some(&account.email));

    if let Some(user) = find_user(ctx, &account)? {
        ctx.http.delete(&user_url(&user.uuid))?;
        ctx.log.info("removed member", &[("user_uuid", &user.uuid)]);

        return Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        });
    }

    let invite = if email.is_empty() {
        None
    } else {
        find_invite(ctx, &email)?
    };

    let Some(invite) = invite else {
        return Ok(RevokeResponse {
            outcome: Outcome::NoChange as i32,
        });
    };

    ctx.http
        .delete(&url(&format!("/users-invite/{}", escape(&invite.invite_uuid))))?;
    ctx.log
        .info("cancelled invitation", &[("invite_uuid", &invite.invite_uuid)]);

    Ok(RevokeResponse {
        outcome: Outcome::Applied as i32,
    })
}
