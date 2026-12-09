//! Ported from the TypeScript connector's tests, with the same fixtures.

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState, Outcome,
    ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::Claude;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const B: &str = "https://api.anthropic.com/v1/organizations";
const HOSTS: &[&str] = &["api.anthropic.com"];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[], interactions)
}

fn from_fixture(name: &str) -> Run {
    Run::from_fixture(HOSTS, &[], fixture(DIR, name))
}

fn list(data: Value) -> Value {
    json!({ "data": data, "has_more": false })
}

fn get(path: &str, body: Value) -> Interaction {
    expect("GET", &format!("{B}{path}"), answer(200, body))
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn resource(kind: &str, id: &str) -> ResourceRef {
    ResourceRef {
        kind: kind.into(),
        external_id: id.into(),
        name: String::new(),
    }
}

fn org() -> ResourceRef {
    resource("organization", "claude")
}

fn grant_of(account: AccountRef, resource: ResourceRef, role: &str, state: GrantState) -> Grant {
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
        grant: Some(grant_of(account, resource, role, GrantState::Unspecified)),
        ..Default::default()
    };

    Claude.grant(&r.ctx, &req)
}

fn revoke(r: &Run, grant: &Grant) -> Result<RevokeResponse, Error> {
    let req = RevokeRequest {
        grant: Some(grant.clone()),
        ..Default::default()
    };

    Claude.revoke(&r.ctx, &req)
}

fn verify(r: &Run, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    Claude.verify(&r.ctx, &req).unwrap()
}

fn outcome(res: &GrantResponse) -> Outcome {
    Outcome::try_from(res.outcome).unwrap()
}

fn revoke_outcome(res: &RevokeResponse) -> Outcome {
    Outcome::try_from(res.outcome).unwrap()
}

fn ola() -> Interaction {
    get(
        "/users?limit=1000&email=ola@x.com",
        list(json!([{ "id": "u2", "email": "ola@x.com", "role": "user" }])),
    )
}

#[test]
fn only_user_and_managed_can_be_set() {
    let r = run(vec![]);

    let err = grant(&r, by_email("a@x.com"), org(), "owner").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn idp_managed_membership_points_to_the_identity_provider() {
    let body = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "Membership is managed by SCIM" } });
    let r = run(vec![
        ola(),
        expect("DELETE", &format!("{B}/users/u2"), answer(400, body)),
    ]);

    let err = revoke(&r, &grant_of(by_email("ola@x.com"), org(), "user", GrantState::Active)).unwrap_err();

    assert_eq!(err.code, Code::Conflict);
    assert!(err.message.contains("managed by SCIM"));
    assert!(err.hint.unwrap().contains("identity provider"));
}

#[test]
fn changes_user_to_managed() {
    let r = run(vec![
        ola(),
        expect_body(
            "POST",
            &format!("{B}/users/u2"),
            json!({ "role": "managed" }),
            answer(200, json!({ "id": "u2", "email": "ola@x.com", "role": "managed" })),
        ),
    ]);

    let res = grant(&r, by_email("ola@x.com"), org(), "managed").unwrap();

    assert_eq!(outcome(&res), Outcome::Applied);
    r.assert_all_used();
}

#[test]
fn groups_synced_from_the_identity_provider_are_refused_before_any_change() {
    let r = run(vec![
        ola(),
        get(
            "/rbac_groups/g9/members?limit=1000",
            json!({ "data": [], "next_page": null }),
        ),
        get(
            "/rbac_groups/g9",
            json!({ "id": "g9", "name": "okta-design", "source_type": "scim" }),
        ),
    ]);

    let err = grant(&r, by_email("ola@x.com"), resource("group", "g9"), "member").unwrap_err();

    assert_eq!(err.code, Code::Conflict);
    assert!(err.message.contains("okta-design"));
    assert!(err.hint.unwrap().contains("identity provider"));
}

#[test]
fn an_enterprise_api_key_belongs_to_the_organization_not_a_person() {
    let r = run(vec![]);

    let res = Claude.who_am_i(&r.ctx).unwrap();

    assert!(!res.personal);
    assert!(res.account.is_none());
}

#[test]
fn group_pages_follow_next_page() {
    let r = run(vec![
        ola(),
        get(
            "/rbac_groups/g1/members?limit=1000",
            json!({ "data": [{ "user_id": "u1" }], "next_page": "p2" }),
        ),
        get(
            "/rbac_groups/g1/members?limit=1000&page=p2",
            json!({ "data": [{ "user_id": "u2" }], "next_page": null }),
        ),
    ]);

    let res = grant(&r, by_email("ola@x.com"), resource("group", "g1"), "member").unwrap();

    assert_eq!(outcome(&res), Outcome::NoChange);
    r.assert_all_used();
}

#[test]
fn sync_lists_members_pending_invitations_and_group_members_across_pages() {
    let r = from_fixture("sync");

    let grants = all_grants(&Claude, &r.ctx).unwrap();

    let rows: Vec<(String, String, String, String, GrantState)> = grants
        .iter()
        .map(|g| {
            let resource = g.resource.clone().unwrap();
            let name = if resource.name.is_empty() {
                resource.external_id
            } else {
                resource.name
            };

            (
                resource.kind,
                name,
                g.account.clone().unwrap().email,
                g.role.clone(),
                g.state(),
            )
        })
        .collect();

    let row = |kind: &str, name: &str, email: &str, role: &str, state: GrantState| {
        (
            kind.to_string(),
            name.to_string(),
            email.to_string(),
            role.to_string(),
            state,
        )
    };

    let org = "Claude organization";

    assert_eq!(
        rows,
        vec![
            row(
                "organization",
                org,
                "sten@acme.example",
                "primary_owner",
                GrantState::Active
            ),
            row("organization", org, "ola@acme.example", "user", GrantState::Active),
            row("organization", org, "kari@acme.example", "managed", GrantState::Active),
            // A stale pending invite for someone who is already a member is not pending access.
            row(
                "organization",
                org,
                "new.hire@acme.example",
                "user",
                GrantState::Pending
            ),
            row("group", "Engineering", "ola@acme.example", "member", GrantState::Active),
            // Member listed without an email: filled in from the user list.
            row(
                "group",
                "Engineering",
                "kari@acme.example",
                "member",
                GrantState::Active
            ),
            row(
                "group",
                "okta-design",
                "kari@acme.example",
                "member",
                GrantState::Active
            ),
        ]
    );

    r.assert_all_used();
}

fn seat(state: GrantState) -> Grant {
    grant_of(by_email("kari@acme.example"), org(), "user", state)
}

#[test]
fn invites_the_new_hire_and_verify_sees_the_invitation_pending() {
    let r = from_fixture("onboard");

    let res = grant(&r, by_email("kari@acme.example"), org(), "user").unwrap();
    let granted = res.grant.clone().unwrap();

    assert_eq!(outcome(&res), Outcome::PendingAccept);
    assert_eq!(granted.state(), GrantState::Pending);
    assert_eq!(granted.account.clone().unwrap().external_id, "invite_01Kari");

    let present = verify(&r, &granted, Expectation::Present);

    assert!(present.matches);
    assert_eq!(present.observed.unwrap().state(), GrantState::Pending);

    r.assert_all_used();
}

#[test]
fn once_accepted_verify_sees_an_active_member() {
    let r = from_fixture("accepted");

    let res = verify(&r, &seat(GrantState::Pending), Expectation::Present);
    let observed = res.observed.unwrap();

    assert!(res.matches);
    assert_eq!(observed.state(), GrantState::Active);
    assert_eq!(observed.account.unwrap().external_id, "user_01Kari");
}

#[test]
fn offboarding_removes_the_member_and_verify_sees_no_access() {
    let r = from_fixture("offboard");

    let res = revoke(&r, &seat(GrantState::Active)).unwrap();

    assert_eq!(revoke_outcome(&res), Outcome::Applied);
    assert!(verify(&r, &seat(GrantState::Active), Expectation::Absent).matches);

    r.assert_all_used();
}

#[test]
fn the_lifecycle_fixture_replays() {
    let r = from_fixture("lifecycle");

    assert!(!all_accounts(&Claude, &r.ctx).unwrap().is_empty());
    assert!(!all_grants(&Claude, &r.ctx).unwrap().is_empty());

    let res = grant(
        &r,
        by_email("ola@example.com"),
        resource("group", "rbacgrp_01Eng"),
        "member",
    )
    .unwrap();
    let granted = res.grant.unwrap();

    assert_eq!(Outcome::try_from(res.outcome).unwrap(), Outcome::Applied);
    assert!(verify(&r, &granted, Expectation::Present).matches);
    assert_eq!(revoke_outcome(&revoke(&r, &granted).unwrap()), Outcome::Applied);
    assert!(verify(&r, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}
