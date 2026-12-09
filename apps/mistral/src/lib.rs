//! Mistral organization members (Le Chat, Mistral Code, La Plateforme)
//! through the Mistral Admin API — Enterprise, Preview. Verified against
//! docs.mistral.ai/admin/admin-api on 2026-10-17.
//!
//! - `organization` / member | billing_manager | organization_admin
//! - `product` (chat | mistral_code) / user: a seat (`subscription_types`)
//!
//! Quirks: user objects carry roles as `raw_role` / `raw_roles`; inviting an
//! existing member answers 200 with `already_members`; DELETE answers 200.

mod list;
mod org;
mod products;

#[cfg(test)]
mod tests;

use serde::Deserialize;
use wayfold_connector::{
    AccountRef, AccountsPage, Code, Connector, Ctx, Error, GrantRequest, GrantResponse, GrantsPage, ResourceRef,
    Result, RevokeRequest, RevokeResponse, escape,
};

const BASE_URL: &str = "https://api.mistral.ai/v1/admin";

const PAGE_SIZE: usize = 100;

const ORG: &str = "organization";
const PRODUCT: &str = "product";

const ROLES: [&str; 3] = ["member", "billing_manager", "organization_admin"];

/// The products a seat can be for: our id and Mistral's subscription type.
const PRODUCTS: [(&str, &str); 2] = [("chat", "CHAT"), ("mistral_code", "MISTRAL_CODE")];

pub struct Mistral;

wayfold_connector::export!(Mistral);

#[derive(Clone, Debug, Deserialize)]
struct User {
    uuid: String,

    #[serde(default)]
    email: Option<String>,

    #[serde(default)]
    name: Option<String>,

    #[serde(default)]
    first_name: Option<String>,

    #[serde(default)]
    last_name: Option<String>,

    #[serde(default)]
    raw_role: Option<String>,

    #[serde(default)]
    raw_roles: Option<Vec<String>>,

    #[serde(default)]
    subscription_types: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct UsersPage {
    #[serde(default)]
    members: Vec<User>,

    #[serde(default)]
    total: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
struct Invite {
    invite_uuid: String,
    email: String,

    #[serde(default)]
    role: Option<String>,

    #[serde(default)]
    roles: Option<Vec<String>>,
}

/// Trimmed and lower-cased; missing is empty.
fn lower(s: Option<&str>) -> String {
    s.map(|s| s.trim().to_lowercase()).unwrap_or_default()
}

/// The first org role we recognise, normalised to the API's role_names
/// spelling.
fn role_of(roles: &[Option<&str>]) -> String {
    for r in roles {
        let v = lower(*r);

        if ROLES.contains(&v.as_str()) {
            return v;
        }
    }

    let first = roles.iter().flatten().find(|r| !r.is_empty());
    let role = lower(first.copied());

    if role.is_empty() {
        return "member".into();
    }

    role
}

impl User {
    fn email(&self) -> String {
        lower(self.email.as_deref())
    }

    fn role(&self) -> String {
        let mut roles: Vec<Option<&str>> = self.raw_roles.iter().flatten().map(|r| Some(r.as_str())).collect();

        roles.push(self.raw_role.as_deref());

        role_of(&roles)
    }

    fn seats(&self) -> Vec<String> {
        self.subscription_types.clone().unwrap_or_default()
    }

    fn has_seat(&self, kind: &str) -> bool {
        self.seats().iter().any(|t| t == kind)
    }

    fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.uuid.clone(),
            email: self.email(),
            handle: String::new(),
        }
    }

    fn display_name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }

        let parts: Vec<&str> = [self.first_name.as_deref(), self.last_name.as_deref()]
            .into_iter()
            .flatten()
            .filter(|p| !p.is_empty())
            .collect();

        parts.join(" ")
    }
}

impl Invite {
    fn email(&self) -> String {
        lower(Some(&self.email))
    }

    fn role(&self) -> String {
        let mut roles: Vec<Option<&str>> = self.roles.iter().flatten().map(|r| Some(r.as_str())).collect();

        roles.push(self.role.as_deref());

        role_of(&roles)
    }

    fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.invite_uuid.clone(),
            email: self.email(),
            handle: String::new(),
        }
    }
}

fn org_resource() -> ResourceRef {
    ResourceRef {
        kind: ORG.into(),
        external_id: "mistral".into(),
        name: "Mistral organization".into(),
    }
}

fn product_resource(id: &str) -> ResourceRef {
    let name = if id == "chat" { "Le Chat" } else { "Mistral Code" };

    ResourceRef {
        kind: PRODUCT.into(),
        external_id: id.into(),
        name: name.into(),
    }
}

fn url(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn user_url(uuid: &str) -> String {
    url(&format!("/users/{}", escape(uuid)))
}

fn email_required() -> Error {
    Error::new(Code::InvalidRequest, "Mistral identifies people by email")
}

/// The request's email, normalised; Mistral finds and invites people by it.
fn email_of(account: &AccountRef) -> Result<String> {
    let email = lower(Some(&account.email));

    if email.is_empty() {
        return Err(email_required());
    }

    Ok(email)
}

fn invites(ctx: &Ctx) -> Result<Vec<Invite>> {
    ctx.http.get(&url("/users-invite"), &[])
}

fn find_invite(ctx: &Ctx, email: &str) -> Result<Option<Invite>> {
    let found = invites(ctx)?.into_iter().find(|i| i.email() == email);

    Ok(found)
}

/// The member an account names: by email, or by uuid when there's no email.
fn find_user(ctx: &Ctx, account: &AccountRef) -> Result<Option<User>> {
    let email = lower(Some(&account.email));

    if email.is_empty() && !account.external_id.is_empty() {
        return ctx.http.find(&user_url(&account.external_id), &[]);
    }

    if email.is_empty() {
        return Err(email_required());
    }

    let page_size = PAGE_SIZE.to_string();
    let query = [
        ("email", email.as_str()),
        ("page", "1"),
        ("page_size", page_size.as_str()),
    ];
    let page: UsersPage = ctx.http.get(&url("/users"), &query)?;

    // The filter's matching rules aren't documented, so compare exactly here.
    let found = page.members.into_iter().find(|u| u.email() == email);

    Ok(found)
}

fn unknown_kind(kind: &str) -> Error {
    Error::new(Code::InvalidRequest, format!("Unknown resource kind \"{kind}\""))
}

impl Connector for Mistral {
    /// Members with their role and seats, then invitations no member has
    /// accepted.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        list::list_grants(ctx, cursor)
    }

    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        list::list_accounts(ctx, cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let want = req.grant.clone().unwrap_or_default();
        let kind = want.resource.as_ref().map(|r| r.kind.as_str()).unwrap_or_default();

        match kind {
            ORG => org::grant(ctx, &want),
            PRODUCT => products::grant(ctx, &want),
            _ => Err(unknown_kind(kind)),
        }
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let grant = req.grant.clone().unwrap_or_default();
        let kind = grant.resource.as_ref().map(|r| r.kind.as_str()).unwrap_or_default();

        match kind {
            ORG => org::revoke(ctx, &grant),
            PRODUCT => products::revoke(ctx, &grant),
            _ => Err(unknown_kind(kind)),
        }
    }
}
