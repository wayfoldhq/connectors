use serde::{Deserialize, Serialize};
use serde_json::json;
use wayfold_connector::{
    Account, AccountRef, AccountStatus, AccountsPage, Code, Error, Expectation, Grant, GrantResponse, GrantState,
    GrantsPage, Outcome, Result, RevokeResponse, VerifyResponse, decode_cursor, encode_cursor, escape, same_account,
    same_email,
};

use crate::projects::{GrantsCursor, ProjectsCursor};
use crate::{Connection, PAGE_SIZE, with_key_hint};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Member {
    pub member: Membership,
    pub user: User,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Membership {
    pub id: String,
    pub role: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct User {
    pub email: String,

    #[serde(default)]
    pub deactivated_at: Option<String>,
}

#[derive(Deserialize)]
struct MembersPage {
    members: Vec<Member>,

    #[serde(default)]
    pagination: Pagination,
}

#[derive(Default, Deserialize)]
struct Pagination {
    #[serde(default)]
    next: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Invitation {
    pub id: String,
    pub email: String,
    pub role: String,
}

#[derive(Deserialize)]
struct Invitations {
    invitations: Vec<Invitation>,
}

impl Member {
    fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.member.id.clone(),
            email: self.user.email.clone(),
            handle: String::new(),
        }
    }
}

impl Invitation {
    fn account(&self) -> AccountRef {
        AccountRef {
            external_id: self.id.clone(),
            email: self.email.clone(),
            handle: String::new(),
        }
    }
}

/// What one page of the organization's members leaves for the next: Neon's
/// cursor, the invitations not yet matched to a member, and the cursors
/// already seen (Neon has returned the same one twice).
#[derive(Default, Deserialize, Serialize)]
struct OrgCursor {
    next: String,
    invitations: Vec<Invitation>,
    seen: Vec<String>,
}

/// One page of the organization: members, and after the last page, the
/// invitations no member has accepted.
struct OrgPage {
    members: Vec<Member>,
    pending: Vec<Invitation>,
    next: Vec<u8>,
}

impl Connection<'_> {
    fn member_grant(&self, m: &Member) -> Grant {
        Grant {
            account: Some(m.account()),
            resource: Some(self.organization()),
            role: m.member.role.clone(),
            state: GrantState::Active as i32,
            expires_at: None,
        }
    }

    fn invitation_grant(&self, i: &Invitation) -> Grant {
        Grant {
            account: Some(i.account()),
            resource: Some(self.organization()),
            role: i.role.clone(),
            state: GrantState::Pending as i32,
            expires_at: None,
        }
    }

    fn members_page(&self, cursor: &str) -> Result<MembersPage> {
        self.ctx
            .http
            .get(&self.org_url("/members"), &[("limit", PAGE_SIZE), ("cursor", cursor)])
    }

    fn invitations(&self) -> Result<Vec<Invitation>> {
        let all: Invitations = self.ctx.http.get(&self.org_url("/invitations"), &[])?;

        Ok(all.invitations)
    }

    /// Reads one page of members. The invitations are read with the first
    /// page and carried in the cursor: each one a member accepts is dropped
    /// as its member's page goes by, and what's left after the last page is
    /// pending.
    fn read_org_page(&self, cursor: &[u8]) -> Result<OrgPage> {
        let mut state: OrgCursor = decode_cursor(cursor)?;

        if cursor.is_empty() {
            state.invitations = self.invitations()?;
        }

        let page = self.members_page(&state.next)?;

        state
            .invitations
            .retain(|i| !page.members.iter().any(|m| same_email(&m.user.email, &i.email)));

        let next = page.pagination.next.unwrap_or_default();

        if page.members.is_empty() || next.is_empty() {
            return Ok(OrgPage {
                members: page.members,
                pending: state.invitations,
                next: Vec::new(),
            });
        }

        if state.seen.contains(&next) {
            return Err(Error::new(
                Code::Upstream,
                "Neon returned the same members cursor twice",
            ));
        }

        state.seen.push(next.clone());
        state.next = next;

        Ok(OrgPage {
            members: page.members,
            pending: Vec::new(),
            next: encode_cursor(&state)?,
        })
    }

    pub(crate) fn list_accounts(&self, cursor: &[u8]) -> Result<AccountsPage> {
        let page = self.read_org_page(cursor)?;
        let mut accounts = Vec::new();

        for m in &page.members {
            let status = if m.user.deactivated_at.is_some() {
                AccountStatus::Suspended
            } else {
                AccountStatus::Active
            };

            accounts.push(Account {
                external_id: m.member.id.clone(),
                email: m.user.email.clone(),
                status: status as i32,
                ..Default::default()
            });
        }

        for i in &page.pending {
            accounts.push(Account {
                external_id: i.id.clone(),
                email: i.email.clone(),
                status: AccountStatus::Invited as i32,
                ..Default::default()
            });
        }

        Ok(AccountsPage {
            accounts,
            next_cursor: page.next,
        })
    }

    /// The organization's members and pending invitations, then every
    /// project's shares.
    pub(crate) fn list_grants(&self, cursor: &[u8]) -> Result<GrantsPage> {
        let phase: GrantsCursor = decode_cursor(cursor)?;

        if let Some(projects) = phase.projects {
            return self.project_grants(projects);
        }

        let page = self.read_org_page(cursor)?;
        let mut grants: Vec<Grant> = page.members.iter().map(|m| self.member_grant(m)).collect();

        grants.extend(page.pending.iter().map(|i| self.invitation_grant(i)));

        let mut next_cursor = page.next;

        if next_cursor.is_empty() {
            next_cursor = encode_cursor(&GrantsCursor {
                projects: Some(ProjectsCursor::default()),
            })?;
        }

        Ok(GrantsPage { grants, next_cursor })
    }

    /// Pages through members within one call until one matches the account.
    /// Returns it, and the emails of the members before it.
    fn find_member(&self, account: &AccountRef) -> Result<(Option<Member>, Vec<String>)> {
        let mut emails = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut next = String::new();

        loop {
            let page = self.members_page(&next)?;
            let empty = page.members.is_empty();

            for m in page.members {
                if same_account(&m.account(), account) {
                    return Ok((Some(m), emails));
                }

                emails.push(m.user.email);
            }

            next = page.pagination.next.unwrap_or_default();

            if empty || next.is_empty() {
                return Ok((None, emails));
            }

            if seen.contains(&next) {
                return Err(Error::new(
                    Code::Upstream,
                    "Neon returned the same members cursor twice",
                ));
            }

            seen.push(next.clone());
        }
    }

    /// Invitations whose email is not a member.
    fn pending_invitations(&self, member_emails: &[String]) -> Result<Vec<Invitation>> {
        let mut pending = self.invitations()?;

        pending.retain(|i| !member_emails.iter().any(|email| same_email(email, &i.email)));

        Ok(pending)
    }

    fn check_our_org(&self, grant: &Grant) -> Result<()> {
        let resource = grant.resource.clone().unwrap_or_default();

        if resource.kind == "organization" && resource.external_id == self.org_id {
            return Ok(());
        }

        let message = format!(
            "This connection manages organization {}, not {} {}",
            self.org_id, resource.kind, resource.external_id
        );

        Err(Error::new(Code::InvalidRequest, message))
    }

    pub(crate) fn grant_org(&self, want: &Grant) -> Result<GrantResponse> {
        self.check_our_org(want)?;

        let account = want.account.clone().unwrap_or_default();
        let (found, emails) = self.find_member(&account)?;

        if let Some(m) = found {
            return self.change_role(m, &want.role);
        }

        if account.email.is_empty() {
            return Err(Error::new(
                Code::InvalidRequest,
                "Inviting to Neon needs an email address",
            ));
        }

        let pending = self.pending_invitations(&emails)?;

        if let Some(i) = pending.iter().find(|i| same_email(&i.email, &account.email)) {
            if i.role == want.role {
                return Ok(GrantResponse {
                    outcome: Outcome::NoChange as i32,
                    grant: Some(self.invitation_grant(i)),
                });
            }

            let message = format!("{} already has a pending invitation as {}", account.email, i.role);
            let hint = "Neon can't change or cancel invitations through its API. Wait for the invitation to be accepted, then change the role.";

            return Err(Error::new(Code::Conflict, message).with_hint(hint));
        }

        self.invite(&account.email, &want.role)
    }

    fn change_role(&self, mut m: Member, role: &str) -> Result<GrantResponse> {
        if m.member.role == role {
            return Ok(GrantResponse {
                outcome: Outcome::NoChange as i32,
                grant: Some(self.member_grant(&m)),
            });
        }

        let from = m.member.role.clone();
        let url = self.org_url(&format!("/members/{}", escape(&m.member.id)));

        m.member = self.ctx.http.patch(&url, &json!({ "role": role }))?;

        self.ctx.log.info(
            "changed member role",
            &[("member_id", &m.member.id), ("from", &from), ("to", &m.member.role)],
        );

        Ok(GrantResponse {
            outcome: Outcome::Applied as i32,
            grant: Some(self.member_grant(&m)),
        })
    }

    fn invite(&self, email: &str, role: &str) -> Result<GrantResponse> {
        let body = json!({ "invitations": [{ "email": email, "role": role }] });

        let sent: Invitations = self
            .ctx
            .http
            .post(&self.org_url("/invitations"), &body)
            .map_err(with_key_hint)?;

        let Some(i) = sent.invitations.iter().find(|i| same_email(&i.email, email)) else {
            return Err(Error::new(
                Code::Upstream,
                format!("Neon accepted the invitation for {email} but did not return it"),
            ));
        };

        self.ctx
            .log
            .info("invited member", &[("invitation_id", &i.id), ("role", &i.role)]);

        Ok(GrantResponse {
            outcome: Outcome::PendingAccept as i32,
            grant: Some(self.invitation_grant(i)),
        })
    }

    pub(crate) fn revoke_org(&self, grant: &Grant) -> Result<RevokeResponse> {
        self.check_our_org(grant)?;

        let account = grant.account.clone().unwrap_or_default();
        let (found, emails) = self.find_member(&account)?;

        if let Some(m) = found {
            let url = self.org_url(&format!("/members/{}", escape(&m.member.id)));

            self.ctx.http.delete(&url).map_err(with_key_hint)?;
            self.ctx.log.info("removed member", &[("member_id", &m.member.id)]);

            return Ok(RevokeResponse {
                outcome: Outcome::Applied as i32,
            });
        }

        let pending = self.pending_invitations(&emails)?;

        if let Some(i) = pending.iter().find(|i| same_account(&i.account(), &account)) {
            let message = format!("Neon has no API to cancel the pending invitation for {}", i.email);

            return Err(Error::new(Code::Unsupported, message).with_hint("Cancel the invitation in the Neon Console."));
        }

        Ok(RevokeResponse {
            outcome: Outcome::NoChange as i32,
        })
    }

    /// Looks for the account among members, then among invitations not yet
    /// accepted, and stops at the first match.
    pub(crate) fn verify_org(&self, want: &Grant, expectation: Expectation) -> Result<VerifyResponse> {
        let account = want.account.clone().unwrap_or_default();
        let (found, emails) = self.find_member(&account)?;

        let observed = match found {
            Some(m) => Some(self.member_grant(&m)),
            None => self
                .pending_invitations(&emails)?
                .iter()
                .find(|i| same_account(&i.account(), &account))
                .map(|i| self.invitation_grant(i)),
        };

        let matches = match expectation {
            Expectation::Present => observed.as_ref().is_some_and(|g| g.role == want.role),
            _ => observed.is_none(),
        };

        Ok(VerifyResponse { matches, observed })
    }
}
