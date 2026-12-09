//! Work emails the organization vouches for: single sign-on (SAML name id)
//! and verified domains, read with GraphQL. Never a user's public email.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wayfold_connector::{Code, Error, Result};

use crate::{Connection, MAX_PAGES, lower};

const SAML_QUERY: &str = "query($org: String!, $after: String) {
  organization(login: $org) {
    samlIdentityProvider {
      externalIdentities(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes { samlIdentity { nameId } user { login } }
      }
    }
  }
}";

const DOMAIN_QUERY: &str = "query($org: String!, $after: String) {
  organization(login: $org) {
    membersWithRole(first: 100, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { login organizationVerifiedDomainEmails(login: $org) }
    }
  }
}";

/// Work emails by login (lowercased). Kept in list cursors, so a listing
/// reads them once, not once per page.
#[derive(Serialize, Deserialize, Default, Clone)]
pub(crate) struct Emails {
    by_login: BTreeMap<String, String>,
}

impl Emails {
    pub(crate) fn email_of(&self, login: &str) -> String {
        self.by_login.get(&lower(login)).cloned().unwrap_or_default()
    }

    pub(crate) fn login_for(&self, email: &str) -> Option<String> {
        let email = lower(email);

        self.by_login
            .iter()
            .find(|(_, known)| lower(known) == email)
            .map(|(login, _)| login.clone())
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    data: Option<Value>,

    #[serde(default)]
    errors: Vec<Message>,
}

#[derive(Deserialize)]
struct Message {
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,

    #[serde(default)]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Nodes<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SamlData {
    organization: SamlOrganization,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SamlOrganization {
    #[serde(default)]
    saml_identity_provider: Option<SamlProvider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SamlProvider {
    external_identities: Nodes<Identity>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    #[serde(default)]
    saml_identity: Option<SamlIdentity>,

    #[serde(default)]
    user: Option<Login>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SamlIdentity {
    #[serde(default)]
    name_id: Option<String>,
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainData {
    organization: DomainOrganization,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainOrganization {
    members_with_role: Nodes<DomainMember>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainMember {
    login: String,
    organization_verified_domain_emails: Vec<String>,
}

impl Connection<'_> {
    /// Emails the organization vouches for. Either source may be missing (no
    /// single sign-on, no verified domain, or the App lacks the permission):
    /// that's logged and the rest still works, by login.
    pub(crate) fn vouched_emails(&self) -> Emails {
        let mut emails = Emails::default();

        if let Err(err) = self.saml_emails(&mut emails) {
            self.ctx
                .log
                .warn("no emails from single sign-on", &[("error", &err.message)]);
        }

        if let Err(err) = self.domain_emails(&mut emails) {
            self.ctx
                .log
                .warn("no emails from verified domains", &[("error", &err.message)]);
        }

        emails
    }

    fn saml_emails(&self, into: &mut Emails) -> Result<()> {
        let mut after: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let data: SamlData = self.graphql(SAML_QUERY, after.as_deref())?;

            let Some(provider) = data.organization.saml_identity_provider else {
                return Ok(());
            };

            let identities = provider.external_identities;

            for node in identities.nodes {
                let email = node.saml_identity.and_then(|s| s.name_id).unwrap_or_default();

                let Some(user) = node.user else {
                    continue;
                };

                if email.contains('@') {
                    into.by_login.insert(lower(&user.login), email);
                }
            }

            if !identities.page_info.has_next_page {
                return Ok(());
            }

            after = identities.page_info.end_cursor;
        }

        Ok(())
    }

    fn domain_emails(&self, into: &mut Emails) -> Result<()> {
        let mut after: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let data: DomainData = self.graphql(DOMAIN_QUERY, after.as_deref())?;
            let members = data.organization.members_with_role;

            for node in members.nodes {
                let Some(email) = node.organization_verified_domain_emails.into_iter().next() else {
                    continue;
                };

                // Single sign-on wins over a verified domain.
                into.by_login.entry(lower(&node.login)).or_insert(email);
            }

            if !members.page_info.has_next_page {
                return Ok(());
            }

            after = members.page_info.end_cursor;
        }

        Ok(())
    }

    fn graphql<T: DeserializeOwned>(&self, query: &str, after: Option<&str>) -> Result<T> {
        let body = json!({ "query": query, "variables": { "org": self.org, "after": after } });
        let answer: Answer = self.api.post(&self.url("/graphql"), &body)?;

        if !answer.errors.is_empty() {
            let messages: Vec<String> = answer.errors.into_iter().map(|e| e.message).collect();

            return Err(Error::new(Code::PermissionDenied, messages.join("; ")));
        }

        let data = answer.data.unwrap_or(Value::Null);

        serde_json::from_value(data)
            .map_err(|err| Error::new(Code::Upstream, format!("Unexpected GraphQL response: {err}")))
    }
}
