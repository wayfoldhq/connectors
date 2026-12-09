use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, AccountStatus, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState,
    Outcome, ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::Mistral;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const B: &str = "https://api.mistral.ai/v1/admin";

const HOSTS: &[&str] = &["api.mistral.ai"];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[], interactions)
}

fn get(path: &str, body: Value) -> Interaction {
    expect("GET", &format!("{B}{path}"), answer(200, body))
}

fn user(uuid: &str, email: &str, roles: &[&str], subs: &[&str]) -> Value {
    json!({ "uuid": uuid, "email": email, "raw_role": roles[0], "raw_roles": roles, "subscription_types": subs })
}

fn by_email_search(email: &str, members: Vec<Value>) -> Interaction {
    let total = members.len();

    get(
        &format!("/users?email={email}&page=1&page_size=100"),
        json!({ "members": members, "page": 1, "page_size": 100, "total": total }),
    )
}

fn invite(uuid: &str, email: &str, role: &str) -> Value {
    json!({ "email": email, "invite_uuid": uuid, "role": role, "roles": [role] })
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
    resource("organization", "mistral")
}

fn chat() -> ResourceRef {
    resource("product", "chat")
}

fn grant_of(email: &str, resource: ResourceRef, role: &str) -> Grant {
    Grant {
        account: Some(by_email(email)),
        resource: Some(resource),
        role: role.into(),
        state: GrantState::Active as i32,
        expires_at: None,
    }
}

fn grant(r: &Run, want: Grant) -> Result<GrantResponse, Error> {
    Mistral.grant(
        &r.ctx,
        &GrantRequest {
            grant: Some(want),
            ..Default::default()
        },
    )
}

fn revoke(r: &Run, g: Grant) -> Result<RevokeResponse, Error> {
    Mistral.revoke(
        &r.ctx,
        &RevokeRequest {
            grant: Some(g),
            ..Default::default()
        },
    )
}

fn verify(r: &Run, g: Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(g),
        expectation: expectation as i32,
        ..Default::default()
    };

    Mistral.verify(&r.ctx, &req).unwrap()
}

/// Each grant as "email kind:id role state".
fn describe(grants: &[Grant]) -> Vec<String> {
    grants
        .iter()
        .map(|g| {
            let account = g.account.clone().unwrap_or_default();
            let resource = g.resource.clone().unwrap_or_default();
            let state = if g.state() == GrantState::Pending {
                "pending"
            } else {
                "active"
            };

            format!(
                "{} {}:{} {} {state}",
                account.email, resource.kind, resource.external_id, g.role
            )
        })
        .collect()
}

#[test]
fn sends_the_admin_key_as_x_api_key_not_bearer() {
    let manifest = include_str!("../manifest.yaml");

    assert!(manifest.contains("header: x-api-key"), "{manifest}");
    assert!(manifest.contains("prefix: \"\""), "{manifest}");
}

#[test]
fn lists_members_seats_and_pending_invitations() {
    let r = run(vec![
        get(
            "/users?page=1&page_size=100",
            json!({ "members": [user("u1", "Sten@Example.com", &["organization_admin"], &["CHAT", "MISTRAL_CODE"])], "total": 1 }),
        ),
        get("/users-invite", json!([invite("i1", "kari@example.com", "member")])),
    ]);

    let grants = all_grants(&Mistral, &r.ctx).unwrap();

    assert_eq!(
        describe(&grants),
        vec![
            "sten@example.com organization:mistral organization_admin active",
            "sten@example.com product:chat user active",
            "sten@example.com product:mistral_code user active",
            "kari@example.com organization:mistral member pending",
        ]
    );

    r.assert_all_used();
}

#[test]
fn pages_through_members_and_leaves_out_accepted_invitations() {
    let first: Vec<Value> = (0..100)
        .map(|n| user(&format!("u{n}"), &format!("p{n}@example.com"), &["member"], &[]))
        .collect();

    let r = run(vec![
        get("/users?page=1&page_size=100", json!({ "members": first, "total": 101 })),
        get(
            "/users?page=2&page_size=100",
            json!({ "members": [{ "uuid": "u100", "email": "Kari@example.com", "first_name": "Kari", "last_name": "Nordmann" }], "total": 101 }),
        ),
        get(
            "/users-invite",
            json!([
                invite("i1", "kari@example.com", "member"),
                invite("i2", "new@example.com", "billing_manager")
            ]),
        ),
    ]);

    let accounts = all_accounts(&Mistral, &r.ctx).unwrap();

    assert_eq!(accounts.len(), 102);

    let kari = &accounts[100];

    assert_eq!(kari.email, "kari@example.com");
    assert_eq!(kari.display_name, "Kari Nordmann");
    assert_eq!(kari.status(), AccountStatus::Active);

    let new = &accounts[101];

    assert_eq!(new.external_id, "i2");
    assert_eq!(new.status(), AccountStatus::Invited);

    r.assert_all_used();
}

#[test]
fn changes_an_org_role_with_patch_role_names() {
    let r = run(vec![
        by_email_search("ola@example.com", vec![user("u2", "ola@example.com", &["member"], &[])]),
        expect_body(
            "PATCH",
            &format!("{B}/users/u2"),
            json!({ "role_names": ["billing_manager"] }),
            answer(200, user("u2", "ola@example.com", &["billing_manager"], &[])),
        ),
    ]);

    let res = grant(&r, grant_of("ola@example.com", org(), "billing_manager")).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);

    r.assert_all_used();
}

#[test]
fn assigns_and_removes_a_le_chat_seat_without_touching_other_seats() {
    let add = run(vec![
        by_email_search(
            "ola@example.com",
            vec![user("u2", "ola@example.com", &["member"], &["MISTRAL_CODE"])],
        ),
        expect_body(
            "PATCH",
            &format!("{B}/users/u2"),
            json!({ "subscription_types": ["MISTRAL_CODE", "CHAT"] }),
            answer(
                200,
                user("u2", "ola@example.com", &["member"], &["MISTRAL_CODE", "CHAT"]),
            ),
        ),
    ]);

    let res = grant(&add, grant_of("ola@example.com", chat(), "user")).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);

    add.assert_all_used();

    let remove = run(vec![
        by_email_search(
            "ola@example.com",
            vec![user("u2", "ola@example.com", &["member"], &["MISTRAL_CODE", "CHAT"])],
        ),
        expect_body(
            "PATCH",
            &format!("{B}/users/u2"),
            json!({ "subscription_types": ["MISTRAL_CODE"] }),
            answer(200, user("u2", "ola@example.com", &["member"], &["MISTRAL_CODE"])),
        ),
    ]);

    let res = revoke(&remove, grant_of("ola@example.com", chat(), "user")).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);

    remove.assert_all_used();
}

#[test]
fn a_seat_needs_membership_first() {
    let r = run(vec![by_email_search("new@example.com", vec![])]);

    let err = grant(&r, grant_of("new@example.com", chat(), "user")).unwrap_err();

    assert_eq!(err.code, Code::NotFound);
    assert!(err.hint.unwrap_or_default().contains("organization access first"));
}

#[test]
fn removes_a_member_delete_answers_200() {
    let r = run(vec![
        by_email_search("ola@example.com", vec![user("u2", "ola@example.com", &["member"], &[])]),
        expect(
            "DELETE",
            &format!("{B}/users/u2"),
            answer(200, json!({ "message": "Organization member deleted successfully" })),
        ),
    ]);

    let res = revoke(&r, grant_of("ola@example.com", org(), "member")).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);

    r.assert_all_used();
}

#[test]
fn the_email_filter_is_checked_exactly() {
    let r = run(vec![
        by_email_search(
            "ola@example.com",
            vec![user("u3", "nola@example.com", &["member"], &[])],
        ),
        get("/users-invite", json!([])),
    ]);

    let res = revoke(&r, grant_of("ola@example.com", org(), "member")).unwrap();

    assert_eq!(res.outcome(), Outcome::NoChange);

    r.assert_all_used();
}

#[test]
fn a_pending_invitation_with_another_role_conflicts_and_invalid_emails_are_rejected() {
    let conflict = run(vec![
        by_email_search("kari@example.com", vec![]),
        get("/users-invite", json!([invite("i1", "kari@example.com", "member")])),
    ]);

    let err = grant(&conflict, grant_of("kari@example.com", org(), "organization_admin")).unwrap_err();

    assert_eq!(err.code, Code::Conflict);

    let invalid = run(vec![
        by_email_search("bad@example.com", vec![]),
        get("/users-invite", json!([])),
        expect(
            "POST",
            &format!("{B}/users-invite"),
            answer(
                200,
                json!({ "already_members": [], "invalid_emails": ["bad@example.com"], "invited_members_count": 0 }),
            ),
        ),
    ]);

    let err = grant(&invalid, grant_of("bad@example.com", org(), "member")).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);

    invalid.assert_all_used();
}

/// The recorded lifecycle (test/scenario.yaml): list, invite, verify the
/// pending invitation, cancel it, verify it's gone.
#[test]
fn lifecycle() {
    let r = Run::from_fixture(HOSTS, &[], fixture(DIR, "lifecycle"));

    let grants = all_grants(&Mistral, &r.ctx).unwrap();

    assert_eq!(
        describe(&grants),
        vec![
            "sten@example.com organization:mistral organization_admin active",
            "sten@example.com product:chat user active",
            "sten@example.com product:mistral_code user active",
            "ola@example.com organization:mistral member active",
            "ola@example.com product:chat user active",
            "pending@example.com organization:mistral member pending",
        ]
    );

    let accounts = all_accounts(&Mistral, &r.ctx).unwrap();

    assert_eq!(accounts.len(), 3);
    assert_eq!(accounts[0].display_name, "Sten");

    let res = grant(&r, grant_of("kari@example.com", org(), "member")).unwrap();

    assert_eq!(res.outcome(), Outcome::PendingAccept);

    let pending = res.grant.unwrap();

    assert_eq!(pending.account.clone().unwrap().external_id, "inv-kari");

    let verified = verify(&r, pending.clone(), Expectation::Present);

    assert!(verified.matches);
    assert_eq!(verified.observed.unwrap().state(), GrantState::Pending);

    let res = revoke(&r, pending.clone()).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);
    assert!(verify(&r, pending, Expectation::Absent).matches);

    r.assert_all_used();
}
