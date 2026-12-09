//! Group membership. Only workspace members can be in a group.

use serde::de::IgnoredAny;
use serde_json::json;
use wayfold_connector::{Code, Error, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape};

use crate::{Api, Group, List, scim_managed, user_ref};

/// The only role in a group.
const MEMBER: &str = "member";

fn group_id(grant: &Grant) -> &str {
    grant
        .resource
        .as_ref()
        .map(|r| r.external_id.as_str())
        .unwrap_or_default()
}

impl Api<'_> {
    fn in_group(&self, user_id: &str, group_id: &str) -> Result<bool> {
        let url = self.url(&format!("/users/{}/groups", escape(user_id)));
        let res: List<Group> = self.ctx.http.get(&url, &[])?;

        Ok(res.data.iter().any(|g| g.id == group_id))
    }

    pub(crate) fn grant_group(&self, want: &Grant) -> Result<GrantResponse> {
        if want.role != MEMBER {
            let message = format!("The group role is \"member\", not {:?}", want.role);

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let account = want.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            let who = if account.email.is_empty() {
                "This person"
            } else {
                &account.email
            };

            let message = format!("{who} isn't in the ChatGPT workspace yet");
            let hint = "Give them workspace access first; groups work once they've accepted the invitation.";

            return Err(Error::new(Code::NotFound, message).with_hint(hint));
        };

        let gid = group_id(want);

        let grant = Grant {
            account: Some(user_ref(&user)),
            resource: want.resource.clone(),
            role: MEMBER.to_string(),
            state: GrantState::Active as i32,
            ..Default::default()
        };

        if self.in_group(&user.id, gid)? {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(grant),
            });
        }

        let url = self.url(&format!("/groups/{}/users", escape(gid)));
        let _: IgnoredAny = scim_managed(self.ctx.http.post(&url, &json!({ "user_id": user.id })))?;

        self.ctx
            .log
            .info("added to group", &[("user_id", &user.id), ("group_id", gid)]);

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(grant),
        })
    }

    pub(crate) fn revoke_group(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();
        let gid = group_id(grant);

        let Some(user) = self.find_user(&account)? else {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        };

        if !self.in_group(&user.id, gid)? {
            return Ok(RevokeResponse {
                outcome: Outcome::NoChange as i32,
            });
        }

        let url = self.url(&format!("/groups/{}/users/{}", escape(gid), escape(&user.id)));

        scim_managed(self.ctx.http.delete(&url))?;
        self.ctx
            .log
            .info("removed from group", &[("user_id", &user.id), ("group_id", gid)]);

        Ok(RevokeResponse {
            outcome: Outcome::Applied as i32,
        })
    }

    /// The person's membership of the group, if any.
    pub(crate) fn observe_group(&self, grant: &Grant) -> Result<Option<Grant>> {
        let account = grant.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            return Ok(None);
        };

        if !self.in_group(&user.id, group_id(grant))? {
            return Ok(None);
        }

        Ok(Some(Grant {
            account: Some(user_ref(&user)),
            resource: grant.resource.clone(),
            role: MEMBER.to_string(),
            state: GrantState::Active as i32,
            ..Default::default()
        }))
    }
}
