//! Claude Enterprise (claude.ai organizations) through the Admin API
//! (platform.claude.com/docs/en/manage-claude/user-management, read 2026-10-17).
//! Claude Team has no API.
//!
//! - `organization` / user | managed. Owners, membership admins and the
//!   primary owner can't be changed through the API.
//! - `group` / member: an RBAC group (not SCIM-sourced ones).
//!
//! When the IdP manages membership (SCIM/JIT), the API answers 400 and the
//! change belongs in the IdP.

mod list;

#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState,
    GrantsPage, Http, Outcome, Query, ResourceRef, Result, RevokeRequest, RevokeResponse, VerifyRequest,
    VerifyResponse, WhoAmIResponse, escape,
};

const BASE_URL: &str = "https://api.anthropic.com/v1/organizations";
const HEADERS: &[(&str, &str)] = &[("anthropic-version", "2023-06-01")];

const ORG_ROLES: [&str; 2] = ["user", "managed"];
const PAGE_SIZE: &str = "1000";

/// How many pages a lookup reads before giving up, as in the TypeScript connector.
const MAX_PAGES: u32 = 10_000;

const WRITE_HINT: &str = "Claude won't make this change through the API: the person is an owner, your identity provider (SCIM/JIT) manages membership, or there's no free seat for an invitation. Change it in your identity provider or claude.ai, or add seats.";

pub struct Claude;

wayfold_connector::export!(Claude);

#[derive(Deserialize, Clone)]
pub(crate) struct User {
    id: String,
    email: String,
    name: Option<String>,
    role: String,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Invite {
    id: String,
    email: String,
    role: String,
    status: String,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Group {
    id: String,
    name: Option<String>,
    source_type: Option<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct GroupMember {
    user_id: String,
    email: Option<String>,
}

/// Users and invites page with `after_id`.
#[derive(Deserialize)]
pub(crate) struct Page<T> {
    data: Vec<T>,
    has_more: Option<bool>,
    last_id: Option<String>,
}

impl<T> Page<T> {
    /// The `after_id` of the next page, if there is one.
    fn next(&self) -> Option<String> {
        if self.has_more != Some(true) {
            return None;
        }

        self.last_id.clone().filter(|id| !id.is_empty())
    }
}

/// RBAC groups page with `page` / `next_page` instead of after_id.
#[derive(Deserialize)]
pub(crate) struct GroupPage<T> {
    data: Vec<T>,
    next_page: Option<String>,
}

impl<T> GroupPage<T> {
    fn next(&self) -> Option<String> {
        self.next_page.clone().filter(|page| !page.is_empty())
    }
}

/// One call's API client, with the version header Anthropic asks for.
struct Api<'a> {
    ctx: &'a Ctx,
    http: Http,
}

impl<'a> Api<'a> {
    fn new(ctx: &'a Ctx) -> Api<'a> {
        Api {
            ctx,
            http: ctx.http.with_headers(HEADERS),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{BASE_URL}{path}")
    }

    /// One page of a list that pages with `after_id`.
    fn page<T: DeserializeOwned>(&self, path: &str, query: Query, after: Option<&str>) -> Result<Page<T>> {
        let mut all: Vec<(&str, &str)> = vec![("limit", PAGE_SIZE)];
        all.extend_from_slice(query);
        all.push(("after_id", after.unwrap_or_default()));

        self.http.get(&self.url(path), &all)
    }

    /// One page of a list that pages with `page` / `next_page`.
    fn group_page<T: DeserializeOwned>(&self, path: &str, page: Option<&str>) -> Result<GroupPage<T>> {
        let query = [("limit", PAGE_SIZE), ("page", page.unwrap_or_default())];

        self.http.get(&self.url(path), &query)
    }

    /// The first item of an `after_id` list that `wanted` accepts.
    fn find_in_pages<T: DeserializeOwned>(
        &self,
        path: &str,
        query: Query,
        wanted: impl Fn(&T) -> bool,
    ) -> Result<Option<T>> {
        let mut after: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let page: Page<T> = self.page(path, query, after.as_deref())?;
            let next = page.next();

            if let Some(found) = page.data.into_iter().find(|item| wanted(item)) {
                return Ok(Some(found));
            }

            let Some(next) = next else {
                return Ok(None);
            };

            after = Some(next);
        }

        Ok(None)
    }

    fn find_user(&self, account: &AccountRef) -> Result<Option<User>> {
        let email = lower(&account.email);

        if email.is_empty() && !account.external_id.is_empty() {
            let url = self.url(&format!("/users/{}", escape(&account.external_id)));

            return self.http.find(&url, &[]);
        }

        let email = email_of(account)?;

        self.find_in_pages("/users", &[("email", &email)], |u: &User| lower(&u.email) == email)
    }

    fn find_pending_invite(&self, email: &str) -> Result<Option<Invite>> {
        let query = [("email", email), ("statuses[]", "pending")];

        self.find_in_pages("/invites", &query, |i: &Invite| {
            i.status == "pending" && lower(&i.email) == email
        })
    }

    /// An existing member: set their role if it differs.
    fn set_role(&self, user: &User, role: &str) -> Result<GrantResponse> {
        let grant = grant_of(user_ref(user), organization(), role, GrantState::Active);

        if user.role == role {
            return Ok(granted(Outcome::NoChange, grant));
        }

        let url = self.url(&format!("/users/{}", escape(&user.id)));
        let _: User = write(self.http.post(&url, &json!({ "role": role })))?;

        self.ctx
            .log
            .info("changed role", &[("user_id", &user.id), ("role", role)]);

        Ok(granted(Outcome::Applied, grant))
    }

    fn grant_org(&self, want: &Grant) -> Result<GrantResponse> {
        if !ORG_ROLES.contains(&want.role.as_str()) {
            let message = format!(
                "Role must be one of {}; other roles are set in claude.ai",
                ORG_ROLES.join(", ")
            );

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let email = email_of(&account_of(want))?;
        let by_email = AccountRef {
            email: email.clone(),
            ..Default::default()
        };

        if let Some(user) = self.find_user(&by_email)? {
            return self.set_role(&user, &want.role);
        }

        if let Some(invite) = self.find_pending_invite(&email)? {
            return pending_invite_result(&email, &invite, &want.role);
        }

        let body = json!({ "email": email, "role": want.role });
        let created: Invite = write(self.http.post(&self.url("/invites"), &body))?;

        self.ctx
            .log
            .info("invited", &[("invite_id", &created.id), ("role", &want.role)]);

        let account = AccountRef {
            external_id: created.id,
            email,
            ..Default::default()
        };

        Ok(granted(
            Outcome::PendingAccept,
            grant_of(account, organization(), &want.role, GrantState::Pending),
        ))
    }

    fn revoke_org(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = account_of(grant);

        if let Some(user) = self.find_user(&account)? {
            let url = self.url(&format!("/users/{}", escape(&user.id)));

            write(self.http.delete(&url))?;
            self.ctx.log.info("removed member", &[("user_id", &user.id)]);

            return Ok(revoked(Outcome::Applied));
        }

        let email = lower(&account.email);

        if email.is_empty() {
            return Ok(revoked(Outcome::NoChange));
        }

        let Some(invite) = self.find_pending_invite(&email)? else {
            return Ok(revoked(Outcome::NoChange));
        };

        self.http
            .delete(&self.url(&format!("/invites/{}", escape(&invite.id))))?;
        self.ctx.log.info("cancelled invitation", &[("invite_id", &invite.id)]);

        Ok(revoked(Outcome::Applied))
    }

    fn in_group(&self, group_id: &str, user_id: &str) -> Result<bool> {
        let path = format!("/rbac_groups/{}/members", escape(group_id));
        let mut page: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let members: GroupPage<GroupMember> = self.group_page(&path, page.as_deref())?;

            if members.data.iter().any(|m| m.user_id == user_id) {
                return Ok(true);
            }

            let Some(next) = members.next() else {
                return Ok(false);
            };

            page = Some(next);
        }

        Ok(false)
    }

    /// Groups synced from the identity provider (source_type "scim") can't be
    /// changed through the API.
    fn writable_group(&self, group_id: &str) -> Result<()> {
        let url = self.url(&format!("/rbac_groups/{}", escape(group_id)));
        let group: Group = self.http.get(&url, &[])?;

        if group.source_type.as_deref() != Some("scim") {
            return Ok(());
        }

        let name = group.name.unwrap_or_else(|| group_id.to_string());
        let message = format!("\"{name}\" is synced from your identity provider");

        Err(Error::new(Code::Conflict, message)
            .with_hint("Change its members in your identity provider; Claude doesn't allow it through the API."))
    }

    fn grant_group(&self, want: &Grant) -> Result<GrantResponse> {
        if want.role != "member" {
            let message = format!("The group role is \"member\", not \"{}\"", want.role);

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let account = account_of(want);

        let Some(user) = self.find_user(&account)? else {
            let who = if account.email.is_empty() {
                "This person"
            } else {
                &account.email
            };

            return Err(
                Error::new(Code::NotFound, format!("{who} isn't in the Claude organization yet"))
                    .with_hint("Give them Claude access first; groups work once they've accepted the invitation."),
            );
        };

        let resource = resource_of(want);
        let gid = resource.external_id.clone();
        let grant = grant_of(user_ref(&user), resource, "member", GrantState::Active);

        if self.in_group(&gid, &user.id)? {
            return Ok(granted(Outcome::NoChange, grant));
        }

        self.writable_group(&gid)?;

        let url = self.url(&format!("/rbac_groups/{}/members", escape(&gid)));
        let _: Value = write(self.http.post(&url, &json!({ "user_id": user.id })))?;

        self.ctx
            .log
            .info("added to group", &[("user_id", &user.id), ("group_id", &gid)]);

        Ok(granted(Outcome::Applied, grant))
    }

    fn revoke_group(&self, grant: &Grant) -> Result<RevokeResponse> {
        let gid = resource_of(grant).external_id;

        let Some(user) = self.find_user(&account_of(grant))? else {
            return Ok(revoked(Outcome::NoChange));
        };

        if !self.in_group(&gid, &user.id)? {
            return Ok(revoked(Outcome::NoChange));
        }

        self.writable_group(&gid)?;

        let url = self.url(&format!("/rbac_groups/{}/members/{}", escape(&gid), escape(&user.id)));

        write(self.http.delete(&url))?;
        self.ctx
            .log
            .info("removed from group", &[("user_id", &user.id), ("group_id", &gid)]);

        Ok(revoked(Outcome::Applied))
    }

    /// What the API reports for this person in the organization: member,
    /// pending invitation, or nothing.
    fn observe_org(&self, grant: &Grant) -> Result<Option<Grant>> {
        let account = account_of(grant);

        if let Some(user) = self.find_user(&account)? {
            return Ok(Some(grant_of(
                user_ref(&user),
                organization(),
                &user.role,
                GrantState::Active,
            )));
        }

        let email = lower(&account.email);

        if email.is_empty() {
            return Ok(None);
        }

        let Some(invite) = self.find_pending_invite(&email)? else {
            return Ok(None);
        };

        let account = AccountRef {
            external_id: invite.id,
            email,
            ..Default::default()
        };

        Ok(Some(grant_of(
            account,
            organization(),
            &invite.role,
            GrantState::Pending,
        )))
    }

    /// The person's membership of the group, if any.
    fn observe_group(&self, grant: &Grant) -> Result<Option<Grant>> {
        let Some(user) = self.find_user(&account_of(grant))? else {
            return Ok(None);
        };

        let resource = resource_of(grant);

        if !self.in_group(&resource.external_id, &user.id)? {
            return Ok(None);
        }

        Ok(Some(grant_of(user_ref(&user), resource, "member", GrantState::Active)))
    }
}

/// The API answers 400 for owners and for IdP-managed membership.
fn write<T>(result: Result<T>) -> Result<T> {
    match result {
        Err(err) if err.status == Some(400) => Err(Error {
            code: Code::Conflict,
            hint: Some(WRITE_HINT.to_string()),
            ..err
        }),
        other => other,
    }
}

/// A pending invitation is fine if it already has the role; it can't be changed.
fn pending_invite_result(email: &str, invite: &Invite, role: &str) -> Result<GrantResponse> {
    if invite.role != role {
        let message = format!("{email} already has a pending invitation as {}", invite.role);

        return Err(Error::new(Code::Conflict, message).with_hint("Revoke the invitation and grant again."));
    }

    let account = AccountRef {
        external_id: invite.id.clone(),
        email: email.to_string(),
        ..Default::default()
    };

    Ok(granted(
        Outcome::NoChange,
        grant_of(account, organization(), &invite.role, GrantState::Pending),
    ))
}

pub(crate) fn lower(s: &str) -> String {
    s.trim().to_lowercase()
}

fn email_of(account: &AccountRef) -> Result<String> {
    let email = lower(&account.email);

    if email.is_empty() {
        return Err(Error::new(Code::InvalidRequest, "Claude identifies people by email"));
    }

    Ok(email)
}

pub(crate) fn organization() -> ResourceRef {
    ResourceRef {
        kind: "organization".into(),
        external_id: "claude".into(),
        name: "Claude organization".into(),
    }
}

pub(crate) fn user_ref(user: &User) -> AccountRef {
    AccountRef {
        external_id: user.id.clone(),
        email: lower(&user.email),
        ..Default::default()
    }
}

pub(crate) fn grant_of(account: AccountRef, resource: ResourceRef, role: &str, state: GrantState) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.to_string(),
        state: state as i32,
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

fn account_of(grant: &Grant) -> AccountRef {
    grant.account.clone().unwrap_or_default()
}

fn resource_of(grant: &Grant) -> ResourceRef {
    grant.resource.clone().unwrap_or_default()
}

enum Kind {
    Organization,
    Group,
}

fn kind_of(grant: &Grant) -> Result<Kind> {
    let kind = grant.resource.as_ref().map(|r| r.kind.as_str()).unwrap_or_default();

    match kind {
        "organization" => Ok(Kind::Organization),
        "group" => Ok(Kind::Group),
        _ => Err(Error::new(
            Code::InvalidRequest,
            format!("Unknown resource kind \"{kind}\""),
        )),
    }
}

impl Connector for Claude {
    /// Members, pending invitations not yet accepted, then every group's
    /// members.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Api::new(ctx).list_grants(cursor)
    }

    /// Members, then pending invitations for people who aren't members.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Api::new(ctx).list_accounts(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let want = req.grant.clone().unwrap_or_default();
        let api = Api::new(ctx);

        match kind_of(&want)? {
            Kind::Organization => api.grant_org(&want),
            Kind::Group => api.grant_group(&want),
        }
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let grant = req.grant.clone().unwrap_or_default();
        let api = Api::new(ctx);

        match kind_of(&grant)? {
            Kind::Organization => api.revoke_org(&grant),
            Kind::Group => api.revoke_group(&grant),
        }
    }

    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let want = req.grant.clone().unwrap_or_default();
        let api = Api::new(ctx);

        let observed = match kind_of(&want)? {
            Kind::Organization => api.observe_org(&want)?,
            Kind::Group => api.observe_group(&want)?,
        };

        let matches = match req.expectation() {
            Expectation::Absent => observed.is_none(),
            _ => observed.as_ref().is_some_and(|g| g.role == want.role),
        };

        Ok(VerifyResponse { matches, observed })
    }

    /// Claude Enterprise API keys belong to the organization: they keep
    /// working when the person who created them leaves (platform.claude.com
    /// user-management FAQ).
    fn who_am_i(&self, _ctx: &Ctx) -> Result<WhoAmIResponse> {
        Ok(WhoAmIResponse {
            account: None,
            personal: false,
        })
    }
}
