//! Sign-in access (`tenant` / `user`) and group membership (`group` /
//! `member`): grant, revoke and verify.

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::de::IgnoredAny;
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Expectation, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse,
    VerifyRequest, VerifyResponse, escape, same_account,
};

use crate::{
    Connection, GRAPH, GROUP_SELECT, Group, Kind, Member, Page, Pager, USER_SELECT, User, group_resource, member_ref,
    odata_string, user_ref,
};

const ADMIN_HINT: &str =
    "Microsoft only lets highly privileged roles change administrators. Do this one in the Entra admin center.";

static ALREADY_EXISTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)already exist").unwrap());

/// Disabling or changing admins needs a directory role on Wayfold's app,
/// which we don't ask for.
fn with_admin_hint(err: Error) -> Error {
    if err.status == Some(403) {
        return Error::new(Code::PermissionDenied, err.message).with_hint(ADMIN_HINT);
    }

    err
}

/// Why Graph can't change this group's membership, if it can't.
fn read_only_reason(g: &Group) -> Option<&'static str> {
    let types = g.group_types.as_deref().unwrap_or_default();
    let has_type = |t: &str| types.iter().any(|x| x == t);

    if has_type("DynamicMembership") {
        return Some("its membership is rule-based (dynamic). Change the rule or the person's attributes instead.");
    }

    if g.on_premises_sync_enabled == Some(true) {
        return Some("it is synced from on-premises Active Directory. Change it there.");
    }

    if g.is_assignable_to_role == Some(true) {
        return Some("it can be assigned admin roles, which needs privileged role management.");
    }

    if g.mail_enabled == Some(true) && !has_type("Unified") {
        return Some("it is a mail-enabled security or distribution group. Manage it in Exchange.");
    }

    None
}

fn active(account: AccountRef, resource: wayfold_connector::ResourceRef, role: &str) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.to_string(),
        state: GrantState::Active as i32,
        ..Default::default()
    }
}

fn granted(outcome: Outcome, grant: Grant) -> GrantResponse {
    GrantResponse {
        outcome: outcome as i32,
        grant: Some(grant),
    }
}

fn revoked(outcome: Outcome) -> RevokeResponse {
    RevokeResponse {
        outcome: outcome as i32,
    }
}

/// How an account reference reads in a message.
fn describe(r: &AccountRef) -> &str {
    [&r.email, &r.handle, &r.external_id]
        .into_iter()
        .find(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or_default()
}

impl Connection<'_> {
    fn user_by_path(&self, key: &str) -> Result<Option<User>> {
        let url = format!("{GRAPH}/users/{}", escape(key));

        self.ctx.http.find(&url, &[("$select", USER_SELECT)])
    }

    /// Find a user by id, UPN or mail. `None` when there is none.
    pub(crate) fn find_user(&self, r: &AccountRef) -> Result<Option<User>> {
        if !r.external_id.is_empty() {
            return self.user_by_path(&r.external_id);
        }

        let key = if r.email.is_empty() { &r.handle } else { &r.email };

        if key.is_empty() {
            return Ok(None);
        }

        let direct = self.user_by_path(key)?;

        if direct.is_some() || r.email.is_empty() {
            return Ok(direct);
        }

        let filter = format!("mail eq {}", odata_string(&r.email));
        let page: Page<User> = self.get(
            &format!("{GRAPH}/users"),
            &[("$filter", &filter), ("$select", USER_SELECT)],
        )?;

        Ok(page.value.into_iter().next())
    }

    fn require_user(&self, r: &AccountRef) -> Result<User> {
        let Some(user) = self.find_user(r)? else {
            return Err(Error::new(
                Code::NotFound,
                format!("No Entra user matches {}", describe(r)),
            ));
        };

        Ok(user)
    }

    fn writable_group(&self, group_id: &str) -> Result<Group> {
        let url = format!("{GRAPH}/groups/{}", escape(group_id));
        let group: Group = self.get(&url, &[("$select", GROUP_SELECT)])?;

        let Some(reason) = read_only_reason(&group) else {
            return Ok(group);
        };

        let name = group.display_name.as_deref().unwrap_or(&group.id);
        let message = format!("Wayfold can't change membership of \"{name}\": {reason}");
        let hint = format!("Change the membership of \"{name}\" in Microsoft's admin tools.");

        Err(Error::new(Code::Unsupported, message).with_hint(hint))
    }

    /// The group's direct members that are users, page by page, until
    /// `found` says to stop. Reads no further pages than it takes.
    fn find_member(&self, group_id: &str, mut found: impl FnMut(Member) -> bool) -> Result<()> {
        let mut pager = Pager::new(members_url(group_id));

        loop {
            let (members, next) = self.page::<Member>(&pager)?;

            for m in members {
                if m.is_user() && found(m) {
                    return Ok(());
                }
            }

            let Some(next) = next else {
                return Ok(());
            };

            pager = next;
        }
    }

    fn set_account_enabled(&self, user: &User, enabled: bool) -> Result<()> {
        let url = format!("{GRAPH}/users/{}", escape(&user.id));
        let _: IgnoredAny = self
            .ctx
            .http
            .patch(&url, &json!({ "accountEnabled": enabled }))
            .map_err(with_admin_hint)?;

        Ok(())
    }

    pub(crate) fn grant_tenant(&self, want: &Grant) -> Result<GrantResponse> {
        let account = want.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            let who = if account.email.is_empty() {
                "This person"
            } else {
                &account.email
            };

            return Err(Error::new(Code::Unsupported, format!("{who} has no Entra account"))
                .with_hint("Create the account in Entra ID (or your HR provisioning), then run onboarding again."));
        };

        let grant = active(user_ref(&user), self.tenant(), "user");

        if user.account_enabled == Some(true) {
            return Ok(granted(Outcome::NoChange, grant));
        }

        self.set_account_enabled(&user, true)?;
        self.ctx.log.info("enabled sign-in", &[("user_id", &user.id)]);

        Ok(granted(Outcome::Applied, grant))
    }

    pub(crate) fn revoke_tenant(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            return Ok(revoked(Outcome::NoChange));
        };

        if user.account_enabled == Some(false) {
            return Ok(revoked(Outcome::NoChange));
        }

        self.set_account_enabled(&user, false)?;

        let url = format!("{GRAPH}/users/{}/revokeSignInSessions", escape(&user.id));
        self.ctx.http.send("POST", &url, &[], None).map_err(with_admin_hint)?;

        self.ctx
            .log
            .info("disabled sign-in and revoked sessions", &[("user_id", &user.id)]);

        Ok(revoked(Outcome::Applied))
    }

    pub(crate) fn grant_group(&self, want: &Grant) -> Result<GrantResponse> {
        let account = want.account.clone().unwrap_or_default();
        let group_id = want.resource.clone().unwrap_or_default().external_id;

        let user = self.require_user(&account)?;
        let group = self.writable_group(&group_id)?;
        let grant = active(
            user_ref(&user),
            group_resource(&group.id, group.display_name.as_deref()),
            "member",
        );

        let url = format!("{GRAPH}/groups/{}/members/$ref", escape(&group.id));
        let body = json!({ "@odata.id": format!("{GRAPH}/directoryObjects/{}", user.id) });

        let result: Result<IgnoredAny> = self.ctx.http.post(&url, &body);

        if let Err(err) = result {
            // Graph answers 400 "…references already exist…" when the user is already a member.
            if err.status == Some(400) && ALREADY_EXISTS.is_match(&err.message) {
                return Ok(granted(Outcome::NoChange, grant));
            }

            return Err(with_admin_hint(err));
        }

        self.ctx
            .log
            .info("added to group", &[("user_id", &user.id), ("group_id", &group.id)]);

        Ok(granted(Outcome::Applied, grant))
    }

    pub(crate) fn revoke_group(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();
        let group_id = grant.resource.clone().unwrap_or_default().external_id;

        let Some(user) = self.find_user(&account)? else {
            return Ok(revoked(Outcome::NoChange));
        };

        let group = self.writable_group(&group_id)?;

        // `/$ref` removes the membership. Without it Graph deletes the user object.
        let url = format!("{GRAPH}/groups/{}/members/{}/$ref", escape(&group.id), escape(&user.id));

        if let Err(err) = self.ctx.http.delete(&url) {
            if err.status == Some(404) {
                return Ok(revoked(Outcome::NoChange));
            }

            return Err(with_admin_hint(err));
        }

        self.ctx
            .log
            .info("removed from group", &[("user_id", &user.id), ("group_id", &group.id)]);

        Ok(revoked(Outcome::Applied))
    }

    pub(crate) fn verify(&self, req: &VerifyRequest) -> Result<VerifyResponse> {
        let grant = req.grant.clone().unwrap_or_default();
        let account = grant.account.clone().unwrap_or_default();
        let kind = self.assert_resource(grant.resource.as_ref(), &grant.role)?;

        let mut observed: Option<Grant> = None;

        if kind == Kind::Tenant {
            let user = self.find_user(&account)?;

            if let Some(user) = user.filter(|u| u.account_enabled != Some(false)) {
                observed = Some(active(user_ref(&user), self.tenant(), "user"));
            }
        } else {
            let resource = grant.resource.clone().unwrap_or_default();

            self.find_member(&resource.external_id, |m| {
                let found = member_ref(&m);

                if !same_account(&found, &account) {
                    return false;
                }

                observed = Some(active(found, resource.clone(), "member"));

                true
            })?;
        }

        let matches = if req.expectation() == Expectation::Present {
            observed.is_some()
        } else {
            observed.is_none()
        };

        Ok(VerifyResponse { matches, observed })
    }
}

pub(crate) fn members_url(group_id: &str) -> String {
    format!(
        "{GRAPH}/groups/{}/members?$select=id,userPrincipalName,mail&$top=999",
        escape(group_id)
    )
}
