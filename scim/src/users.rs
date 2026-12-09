//! SCIM Users: `app` access. Finding, creating, reactivating, deactivating
//! and deleting.

use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Map, Value, json};
use wayfold_connector::pb::Person;
use wayfold_connector::{
    AccountRef, Code, Error, Grant, GrantResponse, GrantState, Outcome, Result, RevokeResponse, escape, same_email,
};

use crate::{Connection, Deprovision, Lookup, MAX_PAGES};

const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScimUser {
    pub(crate) id: String,

    #[serde(default)]
    pub(crate) user_name: Option<String>,

    #[serde(default)]
    pub(crate) display_name: Option<String>,

    #[serde(default)]
    pub(crate) active: Option<bool>,

    #[serde(default)]
    emails: Option<Vec<Email>>,
}

#[derive(Deserialize)]
struct Email {
    value: String,

    #[serde(default)]
    primary: Option<bool>,
}

impl ScimUser {
    /// Inactive only when the server says so.
    pub(crate) fn is_active(&self) -> bool {
        self.active != Some(false)
    }

    /// The primary email, else the first, else a userName that is one;
    /// lowercased.
    pub(crate) fn email(&self) -> String {
        let emails = self.emails.as_deref().unwrap_or_default();
        let primary = emails.iter().find(|e| e.primary == Some(true)).or(emails.first());

        if let Some(e) = primary {
            return e.value.to_lowercase();
        }

        match &self.user_name {
            Some(name) if name.contains('@') => name.to_lowercase(),
            _ => String::new(),
        }
    }

    pub(crate) fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.email(),
            handle: self.user_name.clone().unwrap_or_default(),
        }
    }
}

/// A SCIM list response, one page.
#[derive(Deserialize)]
pub(crate) struct ListResponse<T> {
    #[serde(default, rename = "totalResults")]
    total_results: Option<u64>,

    #[serde(default = "Option::default", rename = "Resources")]
    resources: Option<Vec<T>>,
}

impl Connection<'_> {
    /// One page from `start` (1-based), and where the next one starts.
    pub(crate) fn page<T: DeserializeOwned>(&self, path: &str, start: u64) -> Result<(Vec<T>, Option<u64>)> {
        let start_index = start.to_string();
        let count = self.settings.page_size.to_string();
        let query = [("startIndex", start_index.as_str()), ("count", count.as_str())];

        let page: ListResponse<T> = self.get(path, &query)?;
        let items = page.resources.unwrap_or_default();
        let next = start + items.len() as u64;
        let done = items.is_empty() || page.total_results.is_some_and(|total| next > total);

        Ok((items, if done { None } else { Some(next) }))
    }

    /// Every item, within one call.
    pub(crate) fn all<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let mut start = 1;

        for _ in 0..MAX_PAGES {
            let (batch, next) = self.page(path, start)?;

            items.extend(batch);

            let Some(next) = next else {
                return Ok(items);
            };

            start = next;
        }

        let message = format!("{} SCIM paging did not end", self.name);

        Err(Error::new(Code::Upstream, message))
    }

    fn user_path(&self, user: &ScimUser) -> String {
        format!("/Users/{}", escape(&user.id))
    }

    /// The user by id, or by email: a filter, or the whole list on servers
    /// that can't filter.
    pub(crate) fn find_user(&self, account: &AccountRef) -> Result<Option<ScimUser>> {
        if !account.external_id.is_empty() {
            let url = self.url(&format!("/Users/{}", escape(&account.external_id)));

            return self.api().find(&url, &[]);
        }

        let email = if account.email.is_empty() && account.handle.contains('@') {
            account.handle.clone()
        } else {
            account.email.clone()
        };

        if email.is_empty() {
            return Ok(None);
        }

        if self.settings.user_lookup == Lookup::List {
            let users: Vec<ScimUser> = self.all("/Users")?;

            return Ok(users.into_iter().find(|u| same_email(&u.email(), &email)));
        }

        let quoted = email.replace('\\', "\\\\").replace('"', "\\\"");
        let filter = self.settings.user_filter.replace("{email}", &quoted);
        let page: ListResponse<ScimUser> = self.get("/Users", &[("filter", &filter)])?;
        let mut users = page.resources.unwrap_or_default();

        // The match the server should have given; else its first answer.
        if let Some(i) = users.iter().position(|u| same_email(&u.email(), &email)) {
            return Ok(Some(users.swap_remove(i)));
        }

        Ok(users.into_iter().next())
    }

    fn app_grant(&self, user: &ScimUser) -> Grant {
        Grant {
            account: Some(user.account()),
            resource: Some(self.app()),
            role: "user".into(),
            state: GrantState::Active as i32,
            ..Default::default()
        }
    }

    pub(crate) fn grant_app(&self, want: &Grant, person: Option<&Person>) -> Result<GrantResponse> {
        let account = want.account.clone().unwrap_or_default();

        let Some(existing) = self.find_user(&account)? else {
            return self.create_user(&account.email, person);
        };

        if existing.is_active() {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(self.app_grant(&existing)),
            });
        }

        self.set_active(&existing, true)?;
        self.ctx.log.info("reactivated user", &[("user_id", &existing.id)]);

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(self.app_grant(&existing)),
        })
    }

    fn create_user(&self, email: &str, person: Option<&Person>) -> Result<GrantResponse> {
        if email.is_empty() {
            let message = format!("Creating a {} account needs an email address", self.name);

            return Err(Error::new(Code::InvalidRequest, message));
        }

        let mut body = json!({
            "schemas": [USER_SCHEMA],
            "userName": email,
            "emails": [{ "value": email, "primary": true, "type": "work" }],
            "active": true,
        });

        let person = person.cloned().unwrap_or_default();

        if !person.display_name.is_empty() {
            body["displayName"] = json!(person.display_name);
        }

        let named = !person.given_name.is_empty() || !person.family_name.is_empty();

        if self.settings.require_name || named {
            let local = email.split('@').next().unwrap_or(email);
            let given = if person.given_name.is_empty() {
                local
            } else {
                &person.given_name
            };
            let family = if person.family_name.is_empty() {
                local
            } else {
                &person.family_name
            };

            body["name"] = json!({ "givenName": given, "familyName": family });
        }

        let created: ScimUser = self.api().post(&self.url("/Users"), &body)?;

        self.ctx.log.info("created user", &[("user_id", &created.id)]);

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(self.app_grant(&created)),
        })
    }

    pub(crate) fn revoke_app(&self, grant: &Grant) -> Result<RevokeResponse> {
        let account = grant.account.clone().unwrap_or_default();

        let Some(user) = self.find_user(&account)? else {
            return Ok(no_change());
        };

        if self.settings.deprovision == Deprovision::Delete {
            return self.delete_user(&user);
        }

        if !user.is_active() {
            return Ok(no_change());
        }

        self.set_active(&user, false)?;
        self.ctx.log.info("deactivated user", &[("user_id", &user.id)]);

        Ok(applied())
    }

    fn delete_user(&self, user: &ScimUser) -> Result<RevokeResponse> {
        match self.api().delete(&self.url(&self.user_path(user))) {
            Ok(()) => {}
            Err(err) if err.status == Some(404) => return Ok(no_change()),
            Err(err) => return Err(err),
        }

        self.ctx.log.info("deleted user", &[("user_id", &user.id)]);

        Ok(applied())
    }

    pub(crate) fn observe_app(&self, want: &Grant) -> Result<Option<Grant>> {
        let account = want.account.clone().unwrap_or_default();
        let user = self.find_user(&account)?.filter(|u| u.is_active());

        Ok(user.map(|u| self.app_grant(&u)))
    }

    fn set_active(&self, user: &ScimUser, active: bool) -> Result<()> {
        let operations = json!([{ "op": "replace", "path": "active", "value": active }]);

        self.modify(&self.user_path(user), operations, |current| {
            current.insert("active".into(), json!(active));
        })
    }

    /// A PATCH, or on servers without one, a GET and a PUT of the whole
    /// resource with `change` applied.
    pub(crate) fn modify(
        &self,
        path: &str,
        operations: Value,
        change: impl FnOnce(&mut Map<String, Value>),
    ) -> Result<()> {
        let url = self.url(path);

        if self.settings.patch {
            let body = json!({ "schemas": [PATCH_SCHEMA], "Operations": operations });
            let _: IgnoredAny = self.api().patch(&url, &body)?;

            return Ok(());
        }

        let mut current: Map<String, Value> = self.api().get(&url, &[])?;

        change(&mut current);

        let _: IgnoredAny = self.api().put(&url, &current)?;

        Ok(())
    }
}

pub(crate) fn applied() -> RevokeResponse {
    RevokeResponse {
        outcome: Outcome::Applied as i32,
    }
}

pub(crate) fn no_change() -> RevokeResponse {
    RevokeResponse {
        outcome: Outcome::NoChange as i32,
    }
}
