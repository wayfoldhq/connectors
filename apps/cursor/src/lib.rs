//! Cursor team members through the Cursor Admin API
//! (cursor.com/docs/account/teams/admin-api, verified 2026-10-17).
//!
//! Read on Teams; removal is Enterprise only. There is no invite or
//! change-role endpoint, so this connector lists and removes.

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Code, Connector, Ctx, Error, Grant, GrantState, GrantsPage,
    Outcome, ResourceRef, Result, RevokeRequest, RevokeResponse,
};

const BASE_URL: &str = "https://api.cursor.com";

const ENTERPRISE_HINT: &str =
    "Removing members through the API needs a Cursor Enterprise team. Remove them in the Cursor dashboard instead.";

static NOT_A_MEMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)not a member of this team").unwrap());

pub struct Cursor;

wayfold_connector::export!(Cursor);

#[derive(Deserialize)]
struct Member {
    id: String,
    email: String,

    #[serde(default)]
    name: Option<String>,

    role: String,

    #[serde(default, rename = "isRemoved")]
    is_removed: Option<bool>,
}

#[derive(Deserialize)]
struct Members {
    #[serde(rename = "teamMembers")]
    team_members: Vec<Member>,
}

/// What Cursor answers to a removal; read to check its shape.
#[derive(Deserialize)]
#[allow(dead_code)]
struct Removed {
    success: bool,

    #[serde(default, rename = "userId")]
    user_id: Option<String>,

    #[serde(default, rename = "hasBillingCycleUsage")]
    has_billing_cycle_usage: Option<bool>,
}

/// Cursor takes exactly one of userId or email; prefer the id.
#[derive(Serialize)]
enum RemoveBody {
    #[serde(rename = "userId")]
    UserId(String),

    #[serde(rename = "email")]
    Email(String),
}

impl RemoveBody {
    fn of(account: &AccountRef) -> Result<RemoveBody> {
        if !account.external_id.is_empty() {
            return Ok(RemoveBody::UserId(account.external_id.clone()));
        }

        if !account.email.is_empty() {
            return Ok(RemoveBody::Email(account.email.clone()));
        }

        Err(Error::new(Code::InvalidRequest, "Cursor needs a user id or email"))
    }

    /// The field it sends, for the log.
    fn field(&self) -> (&str, &str) {
        match self {
            RemoveBody::UserId(id) => ("userId", id),
            RemoveBody::Email(email) => ("email", email),
        }
    }
}

fn team() -> ResourceRef {
    ResourceRef {
        kind: "team".into(),
        external_id: "cursor".into(),
        name: "Cursor team".into(),
    }
}

impl Member {
    fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.email.to_lowercase(),
            handle: String::new(),
        }
    }
}

fn members(ctx: &Ctx) -> Result<Vec<Member>> {
    let res: Members = ctx.http.get(&format!("{BASE_URL}/teams/members"), &[])?;

    // Removed members may still be listed with isRemoved: true.
    let current = res
        .team_members
        .into_iter()
        .filter(|m| m.is_removed != Some(true))
        .collect();

    Ok(current)
}

impl Connector for Cursor {
    /// One page: Cursor lists the whole team at once.
    fn list_accounts(&self, ctx: &Ctx, _cursor: &[u8]) -> Result<AccountsPage> {
        let accounts = members(ctx)?
            .iter()
            .map(|m| Account {
                external_id: m.id.clone(),
                email: m.email.to_lowercase(),
                display_name: m.name.clone().unwrap_or_default(),
                status: AccountStatus::Active as i32,
                ..Default::default()
            })
            .collect();

        Ok(AccountsPage {
            accounts,
            next_cursor: Vec::new(),
        })
    }

    fn list_grants(&self, ctx: &Ctx, _cursor: &[u8]) -> Result<GrantsPage> {
        let grants = members(ctx)?
            .iter()
            .map(|m| Grant {
                account: Some(m.account()),
                resource: Some(team()),
                role: m.role.clone(),
                state: GrantState::Active as i32,
                expires_at: None,
            })
            .collect();

        Ok(GrantsPage {
            grants,
            next_cursor: Vec::new(),
        })
    }

    fn revoke(&self, ctx: &Ctx, req: &RevokeRequest) -> Result<RevokeResponse> {
        let grant = req.grant.clone().unwrap_or_default();
        let resource = grant.resource.unwrap_or_default();

        if resource.kind != "team" {
            return Err(Error::new(
                Code::InvalidRequest,
                format!("Cursor has no {} resource", resource.kind),
            ));
        }

        let body = RemoveBody::of(&grant.account.unwrap_or_default())?;
        let removed: Result<Removed> = ctx.http.post(&format!("{BASE_URL}/teams/remove-member"), &body);

        match removed {
            Ok(_) => {}

            Err(err) if err.status.is_some() && NOT_A_MEMBER.is_match(&err.message) => {
                return Ok(RevokeResponse {
                    outcome: Outcome::NoChange as i32,
                });
            }

            Err(err) if err.status == Some(403) => {
                return Err(Error::new(Code::PermissionDenied, err.message).with_hint(ENTERPRISE_HINT));
            }

            Err(err) => return Err(err),
        }

        ctx.log.info("removed member", &[body.field()]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }
}
