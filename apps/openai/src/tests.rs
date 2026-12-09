//! Shapes follow OpenAI's OpenAPI spec (github.com/openai/openai-openapi).

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, AccountStatus, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState,
    Outcome, ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::OpenAi;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const B: &str = "https://api.openai.com/v1/organization";

const HOSTS: &[&str] = &["api.openai.com"];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[], interactions)
}

fn list(data: Value, has_more: bool, last_id: Option<&str>) -> Value {
    let mut body = json!({ "object": "list", "data": data, "has_more": has_more });

    if let Some(last_id) = last_id {
        body["last_id"] = json!(last_id);
    }

    body
}

fn get(url: &str, body: Value) -> Interaction {
    expect("GET", url, answer(200, body))
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn org() -> ResourceRef {
    ResourceRef {
        kind: "organization".into(),
        external_id: "openai".into(),
        ..Default::default()
    }
}

fn project(id: &str) -> ResourceRef {
    ResourceRef {
        kind: "project".into(),
        external_id: id.into(),
        ..Default::default()
    }
}

fn want(account: AccountRef, resource: ResourceRef, role: &str, state: GrantState) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.into(),
        state: state as i32,
        ..Default::default()
    }
}

fn grant(r: &Run, account: AccountRef, resource: ResourceRef, role: &str) -> Result<GrantResponse, Error> {
    let req = GrantRequest {
        grant: Some(want(account, resource, role, GrantState::Active)),
        ..Default::default()
    };

    OpenAi.grant(&r.ctx, &req)
}

fn revoke(r: &Run, grant: Grant) -> Result<RevokeResponse, Error> {
    let req = RevokeRequest {
        grant: Some(grant),
        ..Default::default()
    };

    OpenAi.revoke(&r.ctx, &req)
}

fn verify(r: &Run, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    OpenAi.verify(&r.ctx, &req).unwrap()
}

#[test]
fn pages_with_after_last_id_and_skips_accepted_invitations() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=100"),
            list(
                json!([{ "id": "u1", "email": "a@x.com", "role": "owner" }]),
                true,
                Some("u1"),
            ),
        ),
        get(
            &format!("{B}/users?limit=100&after=u1"),
            list(
                json!([{ "id": "u2", "email": "b@x.com", "role": "reader" }]),
                false,
                None,
            ),
        ),
        get(
            &format!("{B}/invites?limit=100"),
            list(
                json!([
                    { "id": "i1", "email": "c@x.com", "role": "reader", "status": "pending" },
                    { "id": "i0", "email": "b@x.com", "role": "reader", "status": "accepted" },
                    { "id": "i9", "email": "d@x.com", "role": "reader", "status": "expired" },
                ]),
                false,
                None,
            ),
        ),
    ]);

    let accounts = all_accounts(&OpenAi, &r.ctx).unwrap();

    let seen: Vec<String> = accounts
        .iter()
        .map(|a| {
            let status = if a.status() == AccountStatus::Active {
                "active"
            } else {
                "invited"
            };

            format!("{}:{status}", a.email)
        })
        .collect();

    assert_eq!(seen, vec!["a@x.com:active", "b@x.com:active", "c@x.com:invited"]);

    r.assert_all_used();
}

#[test]
fn invites_new_people_as_reader_or_owner() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=100&emails[]=kari@x.com"),
            list(json!([]), false, None),
        ),
        get(&format!("{B}/invites?limit=100"), list(json!([]), false, None)),
        expect_body(
            "POST",
            &format!("{B}/invites"),
            json!({ "email": "kari@x.com", "role": "reader" }),
            answer(
                200,
                json!({ "id": "invite-9", "email": "kari@x.com", "role": "reader", "status": "pending" }),
            ),
        ),
    ]);

    let res = grant(&r, by_email("Kari@x.com"), org(), "reader").unwrap();
    let granted = res.grant.unwrap();

    assert_eq!(res.outcome, Outcome::PendingAccept as i32);
    assert_eq!(granted.account.as_ref().unwrap().external_id, "invite-9");
    assert_eq!(granted.state(), GrantState::Pending);

    r.assert_all_used();
}

#[test]
fn changes_an_org_role() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=100&emails[]=ola@x.com"),
            list(
                json!([{ "id": "u2", "email": "ola@x.com", "role": "reader" }]),
                false,
                None,
            ),
        ),
        expect_body(
            "POST",
            &format!("{B}/users/u2"),
            json!({ "role": "owner" }),
            answer(200, json!({ "id": "u2", "email": "ola@x.com", "role": "owner" })),
        ),
    ]);

    let res = grant(&r, by_email("ola@x.com"), org(), "owner").unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    r.assert_all_used();
}

#[test]
fn removes_a_member_or_cancels_their_pending_invitation() {
    let member = run(vec![
        get(
            &format!("{B}/users?limit=100&emails[]=ola@x.com"),
            list(
                json!([{ "id": "u2", "email": "ola@x.com", "role": "reader" }]),
                false,
                None,
            ),
        ),
        expect(
            "DELETE",
            &format!("{B}/users/u2"),
            answer(
                200,
                json!({ "object": "organization.user.deleted", "id": "u2", "deleted": true }),
            ),
        ),
    ]);

    let res = revoke(
        &member,
        want(by_email("ola@x.com"), org(), "reader", GrantState::Active),
    )
    .unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    member.assert_all_used();

    let invited = run(vec![
        get(
            &format!("{B}/users?limit=100&emails[]=kari@x.com"),
            list(json!([]), false, None),
        ),
        get(
            &format!("{B}/invites?limit=100"),
            list(
                json!([{ "id": "invite-9", "email": "kari@x.com", "role": "reader", "status": "pending" }]),
                false,
                None,
            ),
        ),
        expect(
            "DELETE",
            &format!("{B}/invites/invite-9"),
            answer(
                200,
                json!({ "object": "organization.invite.deleted", "id": "invite-9", "deleted": true }),
            ),
        ),
    ]);

    let res = revoke(
        &invited,
        want(by_email("kari@x.com"), org(), "reader", GrantState::Pending),
    )
    .unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    invited.assert_all_used();
}

#[test]
fn projects_need_org_membership_first_and_roles_are_checked() {
    let r = run(vec![get(
        &format!("{B}/users?limit=100&emails[]=new@x.com"),
        list(json!([]), false, None),
    )]);

    let err = grant(&r, by_email("new@x.com"), project("proj_abc"), "member").unwrap_err();

    assert_eq!(err.code, Code::NotFound);
    assert!(err.hint.unwrap().contains("organization access first"));

    let bad = grant(&r, by_email("new@x.com"), org(), "member").unwrap_err();

    assert_eq!(bad.code, Code::InvalidRequest);

    r.assert_all_used();
}

#[test]
fn a_pending_invitation_with_another_role_is_a_conflict() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=100&emails[]=kari@x.com"),
            list(json!([]), false, None),
        ),
        get(
            &format!("{B}/invites?limit=100"),
            list(
                json!([{ "id": "invite-9", "email": "kari@x.com", "role": "reader", "status": "pending" }]),
                false,
                None,
            ),
        ),
    ]);

    let err = grant(&r, by_email("kari@x.com"), org(), "owner").unwrap_err();

    assert_eq!(err.code, Code::Conflict);
    assert_eq!(err.hint.as_deref(), Some("Revoke the invitation and grant again."));

    r.assert_all_used();
}

#[test]
fn unknown_resource_kinds_are_refused() {
    let r = run(vec![]);

    let resource = ResourceRef {
        kind: "team".into(),
        external_id: "t1".into(),
        ..Default::default()
    };

    let err = grant(&r, by_email("a@x.com"), resource, "member").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

/// The conformance cycle on the recorded fixture: list, grant, verify,
/// revoke, verify.
#[test]
fn lifecycle() {
    let r = Run::from_fixture(HOSTS, &[], fixture(DIR, "lifecycle"));

    let accounts = all_accounts(&OpenAi, &r.ctx).unwrap();

    assert!(!accounts.is_empty());
    assert!(accounts.iter().all(|a| !a.external_id.is_empty()));

    let grants = all_grants(&OpenAi, &r.ctx).unwrap();

    assert!(grants.iter().any(|g| {
        let resource = g.resource.clone().unwrap_or_default();

        resource.kind == "project" && resource.name == "Backend"
    }));

    let res = grant(&r, by_email("ola@example.com"), project("proj_abc"), "member").unwrap();
    let granted = res.grant.unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);
    assert_eq!(granted.role, "member");
    assert!(verify(&r, &granted, Expectation::Present).matches);

    let revoked = revoke(&r, granted.clone()).unwrap();

    assert_eq!(revoked.outcome, Outcome::Applied as i32);
    assert!(verify(&r, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}

#[test]
fn lists_active_projects_page_by_page_with_members_emails() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=100"),
            list(
                json!([{ "id": "u1", "email": "Ola@x.com", "role": "owner" }]),
                false,
                None,
            ),
        ),
        get(&format!("{B}/invites?limit=100"), list(json!([]), false, None)),
        get(
            &format!("{B}/projects?limit=100"),
            list(
                json!([
                    { "id": "p1", "name": "One", "status": "active" },
                    { "id": "p0", "name": "Old", "status": "archived" },
                ]),
                true,
                Some("p0"),
            ),
        ),
        get(
            &format!("{B}/projects/p1/users?limit=100"),
            list(json!([{ "id": "u1", "role": "member" }]), true, Some("u1")),
        ),
        get(
            &format!("{B}/projects/p1/users?limit=100&after=u1"),
            list(
                json!([{ "id": "u3", "email": "Kari@x.com", "role": "owner" }]),
                false,
                None,
            ),
        ),
        get(
            &format!("{B}/projects?limit=100&after=p0"),
            list(json!([{ "id": "p2", "status": "active" }]), false, None),
        ),
        get(
            &format!("{B}/projects/p2/users?limit=100"),
            list(json!([]), false, None),
        ),
    ]);

    let grants = all_grants(&OpenAi, &r.ctx).unwrap();

    let seen: Vec<(String, String, String, String)> = grants
        .iter()
        .map(|g| {
            let account = g.account.clone().unwrap_or_default();
            let resource = g.resource.clone().unwrap_or_default();

            (resource.kind, resource.external_id, account.email, g.role.clone())
        })
        .collect();

    let row = |kind: &str, id: &str, email: &str, role: &str| {
        (kind.to_string(), id.to_string(), email.to_string(), role.to_string())
    };

    assert_eq!(
        seen,
        vec![
            row("organization", "openai", "ola@x.com", "owner"),
            row("project", "p1", "ola@x.com", "member"),
            row("project", "p1", "kari@x.com", "owner"),
        ]
    );

    r.assert_all_used();
}
