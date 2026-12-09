//! Generic SCIM 2.0 (RFC 7643, RFC 7644), driven by the connector's manifest.
//!
//! Every app with a standard SCIM endpoint uses this one plugin: its
//! connector folder is a manifest with a `scim:` block, docs, a logo and
//! fixtures, and no code. The host sends the manifest with every call.
//!
//! - `app` with role `user`: an active account. Granting creates the user, or
//!   reactivates them; revoking deactivates (`active=false`) or deletes, as
//!   `scim.deprovision` says.
//! - `group` with role `member`: membership of a SCIM Group.

mod groups;
mod list;
mod users;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use regex_lite::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use wayfold_connector::{
    AccountsPage, Code, Connector, Ctx, Error, Expectation, GrantRequest, GrantResponse, GrantsPage, Http, ResourceRef,
    Result, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, escape,
};

/// Paging stops here even if a server never says it's done.
const MAX_PAGES: u32 = 10_000;

pub struct Scim;

wayfold_connector::export!(Scim);

/// The parts of the manifest this plugin reads.
#[derive(Deserialize)]
struct Manifest {
    id: String,
    name: String,

    #[serde(default)]
    config: BTreeMap<String, ConfigField>,

    #[serde(default)]
    scim: Option<Settings>,
}

#[derive(Deserialize, Default)]
struct ConfigField {
    #[serde(default)]
    pattern: String,
}

/// The manifest's `scim:` block, with the same defaults as its schema.
#[derive(Deserialize)]
pub(crate) struct Settings {
    /// Endpoint root, e.g. https://api.slack.com/scim/v2, with `{config_key}`
    /// filled from the connection's settings.
    base_url: String,

    #[serde(default)]
    pub(crate) user_lookup: Lookup,

    /// For `user_lookup: filter`; `{email}` is replaced, escaped.
    #[serde(default = "default_filter")]
    pub(crate) user_filter: String,

    #[serde(default = "yes")]
    pub(crate) groups: bool,

    /// Whether GET /Groups includes `members`; otherwise each group is read.
    #[serde(default = "yes")]
    pub(crate) group_members_in_list: bool,

    #[serde(default)]
    pub(crate) deprovision: Deprovision,

    /// Without PATCH, a change is a GET and a PUT of the whole resource.
    #[serde(default = "yes")]
    pub(crate) patch: bool,

    #[serde(default = "default_page_size")]
    pub(crate) page_size: u32,

    #[serde(default = "default_content_type")]
    content_type: String,

    /// Send name.givenName and name.familyName when creating a user.
    #[serde(default)]
    pub(crate) require_name: bool,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lookup {
    #[default]
    Filter,
    List,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Deprovision {
    #[default]
    Deactivate,
    Delete,
}

fn yes() -> bool {
    true
}

fn default_filter() -> String {
    r#"userName eq "{email}""#.into()
}

fn default_page_size() -> u32 {
    100
}

fn default_content_type() -> String {
    "application/scim+json".into()
}

/// One call's view of the connection: the app as its manifest describes it,
/// and a client for its SCIM endpoint.
pub(crate) struct Connection<'a> {
    pub(crate) ctx: &'a Ctx,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) settings: Settings,

    base: String,
    api: Http,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let manifest: Manifest = from_connection(ctx.manifest()?, ctx)?;

        let Some(settings) = manifest.scim else {
            let message = format!("{}'s manifest has no scim block", manifest.id);

            return Err(Error::new(Code::InvalidRequest, message));
        };

        check_config(ctx, &manifest.config)?;

        let base = fill(&settings.base_url, ctx)?.trim_end_matches('/').to_string();

        if !base.starts_with("https://") {
            let message = format!("{}'s SCIM endpoint must be https, not {base:?}", manifest.name);

            return Err(Error::new(Code::InvalidRequest, message));
        }
        let accept = format!("{}, application/json", settings.content_type);
        let api = ctx.http.with_headers(&[
            ("accept", accept.as_str()),
            ("content-type", settings.content_type.as_str()),
        ]);

        Ok(Connection {
            ctx,
            id: manifest.id,
            name: manifest.name,
            settings,
            base,
            api,
        })
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.api.get(&self.url(path), query)
    }

    pub(crate) fn api(&self) -> &Http {
        &self.api
    }

    pub(crate) fn app(&self) -> ResourceRef {
        ResourceRef {
            kind: "app".into(),
            external_id: self.id.clone(),
            name: self.name.clone(),
        }
    }

    /// Which of the two kinds of grant this is, or `InvalidRequest` for
    /// anything else.
    fn kind_of(&self, resource: &ResourceRef, role: &str) -> Result<Kind> {
        if resource.kind == "app" && role == "user" && resource.external_id == self.id {
            return Ok(Kind::App);
        }

        if resource.kind == "group" && role == "member" && self.settings.groups {
            return Ok(Kind::Group);
        }

        let message = format!(
            "{} has no {} {} with role {role:?}",
            self.name, resource.kind, resource.external_id
        );

        Err(Error::new(Code::InvalidRequest, message))
    }
}

enum Kind {
    App,
    Group,
}

/// The manifest with each `scim:` setting whose whole value is `{key}`
/// replaced by that connection setting: how the generic SCIM app (`scim/`)
/// leaves its endpoint to the admin. A setting the connection leaves out
/// takes its default. `true`, `false` and numbers become JSON ones.
fn from_connection(mut manifest: Value, ctx: &Ctx) -> Result<Manifest> {
    if let Some(Value::Object(settings)) = manifest.get_mut("scim") {
        let mut unset = Vec::new();

        for (name, value) in settings.iter_mut() {
            let Some(key) = value.as_str().and_then(|v| v.strip_prefix('{')?.strip_suffix('}')) else {
                continue;
            };

            let Ok(given) = ctx.config(key) else {
                unset.push(name.clone());

                continue;
            };

            *value = typed(given);
        }

        for name in unset {
            settings.remove(&name);
        }
    }

    serde_json::from_value(manifest).map_err(|err| {
        Error::new(
            Code::InvalidRequest,
            format!("the manifest and connection settings don't make a SCIM connection: {err}"),
        )
    })
}

fn typed(given: &str) -> Value {
    if let Ok(flag) = given.parse::<bool>() {
        return Value::Bool(flag);
    }

    if let Ok(number) = given.parse::<u32>() {
        return Value::from(number);
    }

    Value::String(given.to_string())
}

/// Each connection setting the manifest gives a pattern must match it.
fn check_config(ctx: &Ctx, fields: &BTreeMap<String, ConfigField>) -> Result<()> {
    for (key, field) in fields {
        if field.pattern.is_empty() {
            continue;
        }

        let Ok(value) = ctx.config(key) else {
            continue;
        };

        let pattern = Regex::new(&field.pattern).map_err(|err| {
            Error::new(
                Code::InvalidRequest,
                format!("the manifest's pattern for {key} is invalid: {err}"),
            )
        })?;

        if !pattern.is_match(value) {
            let message = format!("{key} should match {}, not {value:?}", field.pattern);

            return Err(Error::new(Code::InvalidRequest, message));
        }
    }

    Ok(())
}

/// The base URL with each `{key}` replaced by that connection setting.
fn fill(template: &str, ctx: &Ctx) -> Result<String> {
    let mut out = String::new();
    let mut rest = template;

    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };

        let key = &rest[open + 1..open + close];

        out.push_str(&rest[..open]);
        out.push_str(&escape(ctx.config(key)?));
        rest = &rest[open + close + 1..];
    }

    out.push_str(rest);

    Ok(out)
}

impl Connector for Scim {
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        Connection::new(ctx)?.list_grants(cursor)
    }

    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        Connection::new(ctx)?.list_accounts(cursor)
    }

    fn grant(&self, ctx: &Ctx, req: &GrantRequest) -> Result<GrantResponse> {
        let c = Connection::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();
        let resource = want.resource.clone().unwrap_or_default();

        match c.kind_of(&resource, &want.role)? {
            Kind::App => c.grant_app(&want, req.person.as_ref()),
            Kind::Group => c.grant_group(&want),
        }
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let c = Connection::new(ctx)?;
        let grant = req.grant.clone().unwrap_or_default();
        let resource = grant.resource.clone().unwrap_or_default();

        match c.kind_of(&resource, &grant.role)? {
            Kind::App => c.revoke_app(&grant),
            Kind::Group => c.revoke_group(&grant),
        }
    }

    /// One user, or one user and one group, instead of re-listing everything.
    fn verify(&self, ctx: &Ctx, req: &VerifyRequest) -> Result<VerifyResponse> {
        let c = Connection::new(ctx)?;
        let want = req.grant.clone().unwrap_or_default();
        let resource = want.resource.clone().unwrap_or_default();

        let observed = match c.kind_of(&resource, &want.role)? {
            Kind::App => c.observe_app(&want)?,
            Kind::Group => c.observe_group(&want)?,
        };

        let matches = match req.expectation() {
            Expectation::Absent => observed.is_none(),
            _ => observed.is_some(),
        };

        Ok(VerifyResponse { matches, observed })
    }
}
