//! SCIM Groups: `group` resources, role `member`.

use serde::Deserialize;
use serde_json::json;
use wayfold_connector::{
    AccountRef, Code, Error, Grant, GrantResponse, GrantState, Outcome, ResourceRef, Result, RevokeResponse, escape,
};

use crate::Connection;
use crate::users::{ScimUser, applied, no_change};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScimGroup {
    pub(crate) id: String,

    #[serde(default)]
    display_name: Option<String>,

    #[serde(default)]
    pub(crate) members: Option<Vec<Member>>,
}

#[derive(Deserialize)]
pub(crate) struct Member {
    pub(crate) value: String,
}

impl ScimGroup {
    pub(crate) fn resource(&self) -> ResourceRef {
        ResourceRef {
            kind: "group".into(),
            external_id: self.id.clone(),
            name: self.display_name.clone().unwrap_or_default(),
        }
    }

    fn has(&self, user: &ScimUser) -> bool {
        self.members
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|m| m.value == user.id)
    }
}

impl Connection<'_> {
    fn group_path(&self, id: &str) -> String {
        format!("/Groups/{}", escape(id))
    }

    pub(crate) fn get_group(&self, id: &str) -> Result<ScimGroup> {
        let url = self.url(&self.group_path(id));

        let Some(group) = self.api().find(&url, &[])? else {
            let message = format!("{} has no group {id}", self.name);

            return Err(Error::new(Code::NotFound, message));
        };

        Ok(group)
    }

    fn require_user(&self, account: &AccountRef) -> Result<ScimUser> {
        if let Some(user) = self.find_user(account)? {
            return Ok(user);
        }

        let who = if account.email.is_empty() {
            &account.external_id
        } else {
            &account.email
        };
        let message = format!("{who} has no {} account", self.name);
        let hint = format!("Give them {} access first, then add them to the group.", self.name);

        Err(Error::new(Code::NotFound, message).with_hint(hint))
    }

    fn member_grant(&self, user: &ScimUser, group: &ScimGroup) -> Grant {
        Grant {
            account: Some(user.account()),
            resource: Some(group.resource()),
            role: "member".into(),
            state: GrantState::Active as i32,
            ..Default::default()
        }
    }

    fn group_id(grant: &Grant) -> String {
        grant
            .resource
            .as_ref()
            .map(|r| r.external_id.clone())
            .unwrap_or_default()
    }

    pub(crate) fn grant_group(&self, want: &Grant) -> Result<GrantResponse> {
        let user = self.require_user(&want.account.clone().unwrap_or_default())?;
        let group = self.get_group(&Self::group_id(want))?;
        let grant = self.member_grant(&user, &group);

        if group.has(&user) {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(grant),
            });
        }

        let operations = json!([{ "op": "add", "path": "members", "value": [{ "value": user.id }] }]);

        self.modify(&self.group_path(&group.id), operations, |current| {
            let mut members = current
                .get("members")
                .and_then(|m| m.as_array())
                .cloned()
                .unwrap_or_default();

            members.push(json!({ "value": user.id }));
            current.insert("members".into(), json!(members));
        })?;

        self.ctx
            .log
            .info("added to group", &[("user_id", &user.id), ("group_id", &group.id)]);

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(grant),
        })
    }

    pub(crate) fn revoke_group(&self, grant: &Grant) -> Result<RevokeResponse> {
        let Some(user) = self.find_user(&grant.account.clone().unwrap_or_default())? else {
            return Ok(no_change());
        };

        let group = self.get_group(&Self::group_id(grant))?;

        if !group.has(&user) {
            return Ok(no_change());
        }

        let path = format!(r#"members[value eq "{}"]"#, user.id);
        let operations = json!([{ "op": "remove", "path": path }]);

        self.modify(&self.group_path(&group.id), operations, |current| {
            let members = current
                .get("members")
                .and_then(|m| m.as_array())
                .cloned()
                .unwrap_or_default();
            let kept: Vec<_> = members.into_iter().filter(|m| m["value"] != json!(user.id)).collect();

            current.insert("members".into(), json!(kept));
        })?;

        self.ctx
            .log
            .info("removed from group", &[("user_id", &user.id), ("group_id", &group.id)]);

        Ok(applied())
    }

    pub(crate) fn observe_group(&self, want: &Grant) -> Result<Option<Grant>> {
        let Some(user) = self.find_user(&want.account.clone().unwrap_or_default())? else {
            return Ok(None);
        };

        let group = self.get_group(&Self::group_id(want))?;

        if !group.has(&user) {
            return Ok(None);
        }

        Ok(Some(self.member_grant(&user, &group)))
    }
}
