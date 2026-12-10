//! Dash0 organization members, their roles, and their teams.
//! API: Dash0's REST API (<https://www.dash0.com/docs/api-reference>), checked
//! against its OpenAPI schema on 2026-12-10.
//!
//! Quirks that shape this connector:
//! - Each organization lives in one region, with its own API host; the
//!   connection's `region` picks it (Settings → Endpoints in Dash0).
//! - Lists aren't paged: each comes back whole, as a plain array.
//! - Resources are shaped like Kubernetes objects: a member's id and role
//!   are labels (`dash0.com/id`, `dash0.com/role`), their name and email in
//!   `spec.display`.
//! - Invitations are their own list; an invitee isn't a member until they
//!   accept.
//! - The teams list has only five members of each team; a team's own
//!   endpoint has all of them. Teams have no roles.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Code, Connector, Ctx, Error, Grant, GrantState, GrantsPage,
    ResourceRef, Result, decode_cursor, encode_cursor, escape,
};

/// Teams read in one call: one request each.
const TEAMS_PER_CALL: usize = 25;

const KEY_HINT: &str = "Use an auth token of a Dash0 admin with all permissions (Settings → Auth Tokens); listing invitations needs an admin.";

/// Dash0's regions and their API hosts.
const REGIONS: &[(&str, &str)] = &[
    ("eu-west-1", "api.eu-west-1.aws.dash0.com"),
    ("eu-central-1", "api.eu-central-1.aws.dash0.com"),
    ("us-east-1", "api.us-east-1.aws.dash0.com"),
    ("us-west-2", "api.us-west-2.aws.dash0.com"),
    ("europe-west4", "api.europe-west4.gcp.dash0.com"),
];

pub struct Dash0;

wayfold_connector::export!(Dash0);

#[derive(Default, Deserialize, Serialize)]
struct Cursor {
    #[serde(default)]
    phase: Phase,

    /// Teams already read.
    #[serde(default)]
    offset: usize,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Members,
    Invitations,
    Teams,
}

#[derive(Deserialize)]
struct Member {
    metadata: Metadata,

    #[serde(default)]
    spec: MemberSpec,
}

#[derive(Deserialize, Default)]
struct Metadata {
    #[serde(default)]
    name: String,

    #[serde(default)]
    labels: BTreeMap<String, String>,
}

impl Metadata {
    fn label(&self, key: &str) -> String {
        self.labels.get(key).cloned().unwrap_or_default()
    }
}

#[derive(Deserialize, Default)]
struct MemberSpec {
    #[serde(default)]
    display: Display,
}

#[derive(Deserialize, Default)]
struct Display {
    #[serde(default)]
    email: String,

    #[serde(default, rename = "firstName")]
    first_name: String,

    #[serde(default, rename = "lastName")]
    last_name: String,
}

#[derive(Deserialize)]
struct Invitation {
    metadata: Metadata,

    #[serde(default)]
    spec: InvitationSpec,
}

#[derive(Deserialize, Default)]
struct InvitationSpec {
    #[serde(default, rename = "emailAddress")]
    email_address: String,
}

#[derive(Deserialize)]
struct TeamItem {
    id: String,

    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct TeamDetails {
    #[serde(default)]
    members: Vec<Member>,
}

/// Dash0 writes roles as it shows them ("Admin"); wayfold lowercases them.
fn role(label: &str) -> String {
    label.to_lowercase()
}

impl Member {
    fn id(&self) -> String {
        self.metadata.label("dash0.com/id")
    }

    fn email(&self) -> String {
        if self.spec.display.email.is_empty() {
            return self.metadata.name.clone();
        }

        self.spec.display.email.clone()
    }

    fn account(&self) -> Account {
        let d = &self.spec.display;
        let name = format!("{} {}", d.first_name, d.last_name);

        Account {
            external_id: self.id(),
            email: self.email(),
            handle: String::new(),
            display_name: name.trim().to_string(),
            status: AccountStatus::Active as i32,
            personal: false,
        }
    }

    fn reference(&self) -> AccountRef {
        AccountRef {
            external_id: self.id(),
            email: self.email(),
            handle: String::new(),
        }
    }
}

impl Invitation {
    fn email(&self) -> String {
        if self.spec.email_address.is_empty() {
            return self.metadata.name.clone();
        }

        self.spec.email_address.clone()
    }

    fn account(&self) -> Account {
        Account {
            external_id: self.metadata.label("dash0.com/id"),
            email: self.email(),
            handle: String::new(),
            display_name: String::new(),
            status: AccountStatus::Invited as i32,
            personal: false,
        }
    }
}

struct Connection<'a> {
    ctx: &'a Ctx,
    base: String,
}

impl<'a> Connection<'a> {
    fn new(ctx: &'a Ctx) -> Result<Connection<'a>> {
        let region = ctx.config("region")?;

        let Some((_, host)) = REGIONS.iter().find(|(name, _)| *name == region) else {
            let names: Vec<&str> = REGIONS.iter().map(|(name, _)| *name).collect();

            return Err(Error::new(
                Code::InvalidRequest,
                format!("region should be one of {}, not {region:?}", names.join(", ")),
            ));
        };

        Ok(Connection {
            ctx,
            base: format!("https://{host}/api"),
        })
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.ctx.http.get(&format!("{}{path}", self.base), &[]).map_err(|err| {
            if matches!(err.status, Some(401) | Some(403)) {
                return err.with_hint(KEY_HINT);
            }

            err
        })
    }
}

fn then(phase: Phase) -> Result<Vec<u8>> {
    encode_cursor(&Cursor { phase, offset: 0 })
}

impl Connector for Dash0 {
    /// Members, then invitations.
    fn list_accounts(&self, ctx: &Ctx, cursor: &[u8]) -> Result<AccountsPage> {
        let c = Connection::new(ctx)?;
        let cursor: Cursor = decode_cursor(cursor)?;

        if cursor.phase == Phase::Members {
            let members: Vec<Member> = c.get("/members")?;

            return Ok(AccountsPage {
                accounts: members.iter().map(Member::account).collect(),
                next_cursor: then(Phase::Invitations)?,
            });
        }

        let invitations: Vec<Invitation> = c.get("/members/invitations")?;

        Ok(AccountsPage {
            accounts: invitations.iter().map(Invitation::account).collect(),
            next_cursor: Vec::new(),
        })
    }

    /// Each member's role and each invitation's, then each team's members.
    fn list_grants(&self, ctx: &Ctx, cursor: &[u8]) -> Result<GrantsPage> {
        let c = Connection::new(ctx)?;
        let cursor: Cursor = decode_cursor(cursor)?;
        let organization = ResourceRef {
            kind: "organization".into(),
            external_id: ctx.config("region")?.to_string(),
            name: String::new(),
        };

        match cursor.phase {
            Phase::Members => {
                let members: Vec<Member> = c.get("/members")?;

                let grants = members
                    .iter()
                    .map(|m| Grant {
                        account: Some(m.reference()),
                        resource: Some(organization.clone()),
                        role: role(&m.metadata.label("dash0.com/role")),
                        state: GrantState::Active as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: then(Phase::Invitations)?,
                })
            }
            Phase::Invitations => {
                let invitations: Vec<Invitation> = c.get("/members/invitations")?;

                let grants = invitations
                    .iter()
                    .map(|i| Grant {
                        account: Some(AccountRef {
                            external_id: i.metadata.label("dash0.com/id"),
                            email: i.email(),
                            handle: String::new(),
                        }),
                        resource: Some(organization.clone()),
                        role: role(&i.metadata.label("dash0.com/role")),
                        state: GrantState::Pending as i32,
                        expires_at: None,
                    })
                    .collect();

                Ok(GrantsPage {
                    grants,
                    next_cursor: then(Phase::Teams)?,
                })
            }
            Phase::Teams => {
                let teams: Vec<TeamItem> = c.get("/teams")?;
                let mut grants = Vec::new();

                for team in teams.iter().skip(cursor.offset).take(TEAMS_PER_CALL) {
                    let details: TeamDetails = c.get(&format!("/teams/{}", escape(&team.id)))?;

                    let resource = ResourceRef {
                        kind: "team".into(),
                        external_id: team.id.clone(),
                        name: team.name.clone(),
                    };

                    for m in &details.members {
                        grants.push(Grant {
                            account: Some(m.reference()),
                            resource: Some(resource.clone()),
                            role: "member".into(),
                            state: GrantState::Active as i32,
                            expires_at: None,
                        });
                    }
                }

                let read = cursor.offset + TEAMS_PER_CALL;

                let next_cursor = if read < teams.len() {
                    encode_cursor(&Cursor {
                        phase: Phase::Teams,
                        offset: read,
                    })?
                } else {
                    Vec::new()
                };

                Ok(GrantsPage { grants, next_cursor })
            }
        }
    }
}
