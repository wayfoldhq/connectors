//! Team membership, by the team's slug or name.

use serde::{Deserialize, Serialize};
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Grant, GrantResponse, GrantState, Outcome, ResourceRef, Result, RevokeResponse, escape,
};

use crate::{Connection, lower};

#[derive(Deserialize, Serialize, Clone)]
pub(crate) struct Team {
    pub(crate) id: u64,
    pub(crate) slug: String,
    pub(crate) name: String,
}

#[derive(Deserialize)]
struct TeamMembership {
    state: String,
    role: String,
}

pub(crate) fn team_resource(team: &Team) -> ResourceRef {
    ResourceRef {
        kind: "team".into(),
        external_id: team.slug.clone(),
        name: team.name.clone(),
    }
}

/// One account's place in one team, as GitHub has it now.
struct TeamState {
    team: Team,
    login: String,
    account: AccountRef,
    current: Option<TeamMembership>,
}

impl TeamState {
    fn grant(&self, m: &TeamMembership) -> Grant {
        let state = if m.state == "pending" {
            GrantState::Pending
        } else {
            GrantState::Active
        };

        Grant {
            account: Some(AccountRef {
                handle: self.login.clone(),
                ..self.account.clone()
            }),
            resource: Some(team_resource(&self.team)),
            role: m.role.clone(),
            state: state as i32,
            ..Default::default()
        }
    }
}

impl Connection<'_> {
    pub(crate) fn teams(&self) -> Result<Vec<Team>> {
        self.all_pages(&self.org_url("/teams"), &[])
    }

    /// A team by slug, else by name.
    fn resolve_team(&self, resource: &ResourceRef) -> Result<Team> {
        let url = self.org_url(&format!("/teams/{}", escape(&resource.external_id)));

        if let Some(team) = self.api.find(&url, &[])? {
            return Ok(team);
        }

        let wanted = lower(&resource.external_id);
        let mut named: Vec<Team> = self.teams()?.into_iter().filter(|t| lower(&t.name) == wanted).collect();

        if named.len() == 1 {
            return Ok(named.remove(0));
        }

        let message = if named.is_empty() {
            format!("No team {} in GitHub organization {}", resource.external_id, self.org)
        } else {
            format!(
                "{} teams are named {}; use the team's slug",
                named.len(),
                resource.external_id
            )
        };

        Err(Error::new(Code::NotFound, message))
    }

    fn team_url(&self, team: &Team, login: &str) -> String {
        self.org_url(&format!("/teams/{}/memberships/{}", escape(&team.slug), escape(login)))
    }

    fn team_state(&self, grant: &Grant, doing: &str) -> Result<TeamState> {
        let team = self.resolve_team(&grant.resource.clone().unwrap_or_default())?;
        let account = grant.account.clone().unwrap_or_default();
        let login = self.require_login(&account, doing)?;
        let current = self.api.find(&self.team_url(&team, &login), &[])?;

        Ok(TeamState {
            team,
            login,
            account,
            current,
        })
    }

    /// Someone outside the organization is invited to it, and joins the team
    /// on accepting.
    pub(crate) fn grant_team(&self, want: &Grant) -> Result<GrantResponse> {
        let s = self.team_state(want, "Adding someone to a team")?;

        if let Some(current) = &s.current
            && current.role == want.role
        {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(s.grant(current)),
            });
        }

        let url = self.team_url(&s.team, &s.login);
        let updated: TeamMembership = self.api.put(&url, &json!({ "role": want.role }))?;

        let fields = [
            ("team", s.team.slug.as_str()),
            ("login", s.login.as_str()),
            ("role", updated.role.as_str()),
            ("state", updated.state.as_str()),
        ];

        self.ctx.log.info("added to team", &fields);

        let outcome = if updated.state == "pending" {
            Outcome::PendingAccept
        } else {
            Outcome::Applied
        };

        Ok(GrantResponse {
            outcome: outcome as i32,
            grant: Some(s.grant(&updated)),
        })
    }

    pub(crate) fn revoke_team(&self, grant: &Grant) -> Result<RevokeResponse> {
        let s = self.team_state(grant, "Removing someone from a team")?;

        if s.current.is_none() {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        }

        self.api.delete(&self.team_url(&s.team, &s.login))?;
        self.ctx
            .log
            .info("removed from team", &[("team", &s.team.slug), ("login", &s.login)]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    pub(crate) fn observe_team(&self, want: &Grant) -> Result<Option<Grant>> {
        let s = self.team_state(want, "Checking a team")?;

        Ok(s.current.as_ref().map(|m| s.grant(m)))
    }
}
