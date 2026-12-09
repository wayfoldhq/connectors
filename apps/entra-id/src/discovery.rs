//! Shadow-IT discovery: third-party apps seen through delegated consents
//! (`oauth2PermissionGrants`), SSO assignments (`appRoleAssignedTo` on apps
//! with a single sign-on mode) and application permissions
//! (`appRoleAssignments`). Microsoft's apps, the tenant's own apps and
//! managed identities are left out.
//!
//! The first call reads the directory (users, service principals, consents);
//! every call then looks closer at up to [`APPS_PER_PAGE`] apps. The cursor
//! carries what the first call read and which app is next.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use wayfold_connector::pb::{ConsentType, DiscoveredApp, DiscoveredAppsPage, DiscoverySource};
use wayfold_connector::{AccountRef, Result, decode_cursor, encode_cursor, escape};

use crate::{Connection, GRAPH, account_ref};

/// Apps looked at per page. Each takes one to three Graph lists.
pub(crate) const APPS_PER_PAGE: usize = 20;

/// Owner tenants of Microsoft's own apps.
const MICROSOFT_TENANTS: [&str; 2] = [
    "f8cdef31-a31e-4b4a-93e4-5f571e91255a",
    "72f988bf-86f1-41af-91ab-2d7cd011db47",
];

const MAX_USERS_PER_APP: usize = 500;
const MAX_DOMAINS: usize = 20;

const SP_SELECT: &str = "id,appId,displayName,appOwnerOrganizationId,servicePrincipalType,publisherName,verifiedPublisher,homepage,replyUrls,preferredSingleSignOnMode";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryUser {
    id: String,
    mail: Option<String>,
    user_principal_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifiedPublisher {
    display_name: Option<String>,
    verified_publisher_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServicePrincipal {
    id: String,
    app_id: String,
    display_name: Option<String>,
    app_owner_organization_id: Option<String>,
    service_principal_type: Option<String>,
    publisher_name: Option<String>,
    verified_publisher: Option<VerifiedPublisher>,
    homepage: Option<String>,
    reply_urls: Option<Vec<String>>,
    preferred_single_sign_on_mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionGrant {
    client_id: String,
    consent_type: String,
    principal_id: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppRoleAssignment {
    principal_id: String,
    principal_type: Option<String>,
    app_role_id: String,
    resource_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppRoles {
    app_roles: Option<Vec<AppRole>>,
}

#[derive(Deserialize)]
struct AppRole {
    id: String,
    value: Option<String>,
}

/// A directory user's email and sign-in name, by id.
#[derive(Serialize, Deserialize, Default)]
struct Person {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    email: String,

    #[serde(default, skip_serializing_if = "String::is_empty")]
    handle: String,
}

/// A third-party service principal: what the report needs from it.
#[derive(Serialize, Deserialize)]
struct App {
    /// The service principal's object id.
    id: String,
    app_id: String,
    name: String,
    publisher: String,
    verified: bool,
    domains: Vec<String>,

    /// Set up for single sign-on.
    sso: bool,
}

/// Delegated consents for one app.
#[derive(Serialize, Deserialize, Default)]
struct Consent {
    scopes: BTreeSet<String>,
    admin: bool,

    /// In the order Graph listed them.
    users: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct DiscoveryCursor {
    users: BTreeMap<String, Person>,
    apps: Vec<App>,

    /// By the app's service principal id (`clientId` on a consent).
    consents: BTreeMap<String, Consent>,

    /// App role names (id → value) by resource service principal id.
    role_names: BTreeMap<String, BTreeMap<String, String>>,

    /// The next app to look at.
    next: usize,
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|x| x == item) {
        list.push(item.to_string());
    }
}

/// The host of a URL, or `None` when it isn't one with a host (a custom
/// scheme like `urn:ietf:wg:oauth:2.0:oob`).
fn host_of(raw: &str) -> Option<String> {
    let (scheme, rest) = raw.trim().split_once("://")?;

    if scheme.is_empty() {
        return None;
    }

    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);

    // IPv6 literals are never domains.
    if host_port.starts_with('[') {
        return None;
    }

    let host = host_port.split(':').next().unwrap_or_default();

    Some(host.to_lowercase())
}

/// The app's domains, from its homepage and reply URLs.
fn domains_of(sp: &ServicePrincipal) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let reply_urls = sp.reply_urls.as_deref().unwrap_or_default();

    for raw in sp.homepage.iter().chain(reply_urls) {
        let Some(host) = host_of(raw) else {
            continue;
        };

        let host = host.strip_prefix("www.").unwrap_or(&host);
        let ip_address = host.chars().all(|c| c.is_ascii_digit() || c == '.');

        if host.is_empty() || host == "localhost" || ip_address || !host.contains('.') {
            continue;
        }

        push_unique(&mut out, host);
    }

    out.truncate(MAX_DOMAINS);

    out
}

impl Connection<'_> {
    pub(crate) fn discover(&self, cursor: &[u8], apps_per_page: usize) -> Result<DiscoveredAppsPage> {
        let mut state: DiscoveryCursor = if cursor.is_empty() {
            self.read_directory()?
        } else {
            decode_cursor(cursor)?
        };

        let end = (state.next + apps_per_page).min(state.apps.len());
        let mut apps = Vec::new();

        for i in state.next..end {
            if let Some(app) = self.look_at(&mut state, i)? {
                apps.push(app);
            }
        }

        if end >= state.apps.len() {
            return Ok(DiscoveredAppsPage {
                apps,
                next_cursor: Vec::new(),
            });
        }

        state.next = end;

        Ok(DiscoveredAppsPage {
            apps,
            next_cursor: encode_cursor(&state)?,
        })
    }

    /// Users, third-party service principals and their consents.
    fn read_directory(&self) -> Result<DiscoveryCursor> {
        let mut state = DiscoveryCursor::default();

        let users_url = format!("{GRAPH}/users?$select=id,mail,userPrincipalName&$top=999");

        self.each(&users_url, |u: DirectoryUser| {
            let r = account_ref(&u.id, u.mail.as_deref(), u.user_principal_name.as_deref());
            let person = Person {
                email: r.email,
                handle: r.handle,
            };

            state.users.insert(u.id, person);

            Ok(())
        })?;

        let sp_url = format!("{GRAPH}/servicePrincipals?$select={SP_SELECT}&$top=100");

        self.each(&sp_url, |sp: ServicePrincipal| {
            if self.is_third_party(&sp) {
                state.apps.push(app_of(&sp));
            }

            Ok(())
        })?;

        if state.apps.is_empty() {
            return Ok(state);
        }

        let consents_url = format!("{GRAPH}/oauth2PermissionGrants");

        self.each(&consents_url, |g: PermissionGrant| {
            // Only the apps the report is about.
            if !state.apps.iter().any(|a| a.id == g.client_id) {
                return Ok(());
            }

            let c = state.consents.entry(g.client_id).or_default();

            for scope in g.scope.as_deref().unwrap_or_default().split(' ') {
                if !scope.is_empty() {
                    c.scopes.insert(scope.to_string());
                }
            }

            if g.consent_type == "AllPrincipals" {
                c.admin = true;
            } else if let Some(principal) = g.principal_id.filter(|p| !p.is_empty()) {
                push_unique(&mut c.users, &principal);
            }

            Ok(())
        })?;

        Ok(state)
    }

    /// Not Microsoft's, not this tenant's own, and not a managed identity.
    fn is_third_party(&self, sp: &ServicePrincipal) -> bool {
        if sp.service_principal_type.as_deref() != Some("Application") {
            return false;
        }

        let Some(owner) = sp.app_owner_organization_id.as_deref().map(str::to_lowercase) else {
            return false;
        };

        !owner.is_empty() && !MICROSOFT_TENANTS.contains(&owner.as_str()) && owner != self.tenant_id
    }

    /// The report on one app, or `None` when nothing shows it is in use.
    fn look_at(&self, state: &mut DiscoveryCursor, index: usize) -> Result<Option<DiscoveredApp>> {
        let app = &state.apps[index];
        let role_names = &mut state.role_names;

        let mut sources = Vec::new();
        let mut scopes = BTreeSet::new();
        let mut user_ids: Vec<String> = Vec::new();
        let mut consent = ConsentType::Unspecified;

        if let Some(c) = state.consents.get(&app.id) {
            sources.push(DiscoverySource::Consent as i32);
            scopes.extend(c.scopes.iter().cloned());

            for u in &c.users {
                push_unique(&mut user_ids, u);
            }

            consent = if c.admin { ConsentType::Admin } else { ConsentType::User };
        }

        if app.sso {
            let url = format!(
                "{GRAPH}/servicePrincipals/{}/appRoleAssignedTo?$top=999",
                escape(&app.id)
            );
            let mut assigned = false;

            self.each(&url, |a: AppRoleAssignment| {
                assigned = true;

                if a.principal_type.as_deref() == Some("User") {
                    push_unique(&mut user_ids, &a.principal_id);
                }

                Ok(())
            })?;

            if assigned {
                sources.push(DiscoverySource::Sso as i32);
            }
        }

        let url = format!("{GRAPH}/servicePrincipals/{}/appRoleAssignments", escape(&app.id));
        let mut app_permission = false;

        self.each(&url, |a: AppRoleAssignment| {
            app_permission = true;
            scopes.insert(self.role_name(role_names, &a.resource_id, &a.app_role_id)?);

            Ok(())
        })?;

        if app_permission {
            sources.push(DiscoverySource::AppPermission as i32);
        }

        if sources.is_empty() {
            return Ok(None);
        }

        let users: Vec<AccountRef> = user_ids
            .iter()
            .map(|id| {
                let person = state.users.get(id);

                AccountRef {
                    external_id: id.clone(),
                    email: person.map(|p| p.email.clone()).unwrap_or_default(),
                    handle: person.map(|p| p.handle.clone()).unwrap_or_default(),
                }
            })
            .collect();

        let user_count = users.len() as i32;

        Ok(Some(DiscoveredApp {
            external_id: app.app_id.clone(),
            name: app.name.clone(),
            publisher: app.publisher.clone(),
            verified_publisher: app.verified,
            domains: app.domains.clone(),
            sources,
            scopes: scopes.into_iter().collect(),
            consent: consent as i32,
            users: users.into_iter().take(MAX_USERS_PER_APP).collect(),
            user_count,
            ..Default::default()
        }))
    }

    /// An app role's name, reading the resource's roles once.
    fn role_name(
        &self,
        cache: &mut BTreeMap<String, BTreeMap<String, String>>,
        resource_id: &str,
        app_role_id: &str,
    ) -> Result<String> {
        if !cache.contains_key(resource_id) {
            let url = format!("{GRAPH}/servicePrincipals/{}", escape(resource_id));
            let res: AppRoles = self.get(&url, &[("$select", "appRoles")])?;

            let names = res
                .app_roles
                .unwrap_or_default()
                .into_iter()
                .map(|r| {
                    let value = r.value.unwrap_or_else(|| r.id.clone());

                    (r.id, value)
                })
                .collect();

            cache.insert(resource_id.to_string(), names);
        }

        let name = cache
            .get(resource_id)
            .and_then(|names| names.get(app_role_id))
            .cloned()
            .unwrap_or_else(|| app_role_id.to_string());

        Ok(name)
    }
}

fn app_of(sp: &ServicePrincipal) -> App {
    let verified = sp.verified_publisher.as_ref();

    // The verified publisher's name first, then the one the app gives itself.
    let publisher = verified
        .and_then(|v| v.display_name.clone())
        .or_else(|| sp.publisher_name.clone())
        .unwrap_or_default();

    App {
        id: sp.id.clone(),
        app_id: sp.app_id.clone(),
        name: sp.display_name.clone().unwrap_or_else(|| sp.app_id.clone()),
        publisher,
        verified: verified
            .and_then(|v| v.verified_publisher_id.as_deref())
            .is_some_and(|id| !id.is_empty()),
        domains: domains_of(sp),
        sso: sp
            .preferred_single_sign_on_mode
            .as_deref()
            .is_some_and(|mode| !mode.is_empty()),
    }
}
