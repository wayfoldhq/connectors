//! Shapes follow the ChatGPT Admin API spec v2.5.39.

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState, Outcome,
    ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::ChatGpt;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const WS: &str = "6b0f9a6e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
const B: &str = "https://api.chatgpt.com/v1/manage/workspaces/6b0f9a6e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";

const HOSTS: &[&str] = &["api.chatgpt.com"];
const CONFIG: &[(&str, &str)] = &[("workspace_id", WS)];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, CONFIG, interactions)
}

fn list(data: Value) -> Value {
    json!({ "object": "list", "data": data, "has_more": false })
}

fn get(url: &str, body: Value) -> Interaction {
    expect("GET", url, answer(200, body))
}

fn ola() -> Interaction {
    get(
        &format!("{B}/users?email=ola@x.com"),
        list(json!([{ "id": "u2", "email": "ola@x.com", "role": "member" }])),
    )
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn workspace() -> ResourceRef {
    ResourceRef {
        kind: "workspace".into(),
        external_id: WS.into(),
        ..Default::default()
    }
}

fn group(id: &str) -> ResourceRef {
    ResourceRef {
        kind: "group".into(),
        external_id: id.into(),
        ..Default::default()
    }
}

fn want(account: AccountRef, resource: ResourceRef, role: &str) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(resource),
        role: role.into(),
        state: GrantState::Active as i32,
        ..Default::default()
    }
}

fn grant(r: &Run, account: AccountRef, resource: ResourceRef, role: &str) -> Result<GrantResponse, Error> {
    let req = GrantRequest {
        grant: Some(want(account, resource, role)),
        ..Default::default()
    };

    ChatGpt.grant(&r.ctx, &req)
}

fn revoke(r: &Run, grant: Grant) -> Result<RevokeResponse, Error> {
    let req = RevokeRequest {
        grant: Some(grant),
        ..Default::default()
    };

    ChatGpt.revoke(&r.ctx, &req)
}

fn verify(r: &Run, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    ChatGpt.verify(&r.ctx, &req).unwrap()
}

#[test]
fn scim_managed_members_point_the_person_to_their_identity_provider() {
    let r = run(vec![
        get(
            &format!("{B}/users?email=ola@x.com"),
            list(json!([{ "id": "u2", "email": "ola@x.com", "role": "member", "is_scim_managed": true }])),
        ),
        expect(
            "DELETE",
            &format!("{B}/users/u2"),
            answer(
                409,
                json!({ "error": { "code": "scim_managed_resource", "message": "Managed by SCIM" } }),
            ),
        ),
    ]);

    let err = revoke(&r, want(by_email("ola@x.com"), workspace(), "member")).unwrap_err();

    assert_eq!(err.code, Code::Conflict);
    assert!(err.hint.unwrap().contains("identity provider"));

    r.assert_all_used();
}

#[test]
fn other_conflicts_stay_as_they_are() {
    let r = run(vec![
        ola(),
        expect(
            "DELETE",
            &format!("{B}/users/u2"),
            answer(
                409,
                json!({ "error": { "message": "The last owner can't be removed" } }),
            ),
        ),
    ]);

    let err = revoke(&r, want(by_email("ola@x.com"), workspace(), "member")).unwrap_err();

    assert_eq!(err.code, Code::Conflict);
    assert!(err.hint.is_none());
    assert!(err.message.contains("last owner"));
}

#[test]
fn changes_a_role_and_removes_a_member() {
    let role = run(vec![
        ola(),
        expect_body(
            "POST",
            &format!("{B}/users/u2"),
            json!({ "role": "admin" }),
            answer(200, json!({ "id": "u2", "email": "ola@x.com", "role": "admin" })),
        ),
    ]);

    let res = grant(&role, by_email("ola@x.com"), workspace(), "admin").unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    role.assert_all_used();

    let remove = run(vec![
        ola(),
        expect(
            "DELETE",
            &format!("{B}/users/u2"),
            answer(
                200,
                json!({ "object": "workspace.user.deleted", "id": "u2", "deleted": true }),
            ),
        ),
    ]);

    let res = revoke(&remove, want(by_email("ola@x.com"), workspace(), "member")).unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    remove.assert_all_used();
}

#[test]
fn adds_to_and_removes_from_a_group() {
    let add = run(vec![
        ola(),
        get(&format!("{B}/users/u2/groups"), list(json!([]))),
        expect_body(
            "POST",
            &format!("{B}/groups/grp-eng/users"),
            json!({ "user_id": "u2" }),
            answer(200, json!({ "ok": true })),
        ),
    ]);

    let res = grant(&add, by_email("ola@x.com"), group("grp-eng"), "member").unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    add.assert_all_used();

    let remove = run(vec![
        ola(),
        get(
            &format!("{B}/users/u2/groups"),
            list(json!([{ "id": "grp-eng", "name": "Engineering" }])),
        ),
        expect(
            "DELETE",
            &format!("{B}/groups/grp-eng/users/u2"),
            answer(200, json!({ "ok": true })),
        ),
    ]);

    let res = revoke(&remove, want(by_email("ola@x.com"), group("grp-eng"), "member")).unwrap();

    assert_eq!(res.outcome, Outcome::Applied as i32);

    remove.assert_all_used();
}

#[test]
fn refuses_other_workspaces() {
    let r = run(vec![]);

    let other = ResourceRef {
        kind: "workspace".into(),
        external_id: "other".into(),
        ..Default::default()
    };

    let err = grant(&r, by_email("a@x.com"), other, "member").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn refuses_a_workspace_id_that_isnt_a_uuid() {
    let r = Run::new(HOSTS, &[("workspace_id", "acme")], vec![]);

    let err = grant(&r, by_email("a@x.com"), workspace(), "member").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn groups_only_have_members() {
    let r = run(vec![]);

    let err = grant(&r, by_email("a@x.com"), group("grp-eng"), "admin").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn lists_groups_page_by_page_with_cursor() {
    let r = run(vec![
        get(
            &format!("{B}/users?limit=1000"),
            list(json!([{ "id": "u2", "email": "Ola@x.com", "role": "member" }])),
        ),
        get(&format!("{B}/invites?limit=1000&status=pending"), list(json!([]))),
        get(
            &format!("{B}/groups?limit=100"),
            json!({ "data": [{ "id": "g1", "name": "One" }], "has_more": true, "cursor": "c2" }),
        ),
        get(
            &format!("{B}/groups/g1/users?limit=1000"),
            list(json!([{ "id": "u2" }])),
        ),
        get(
            &format!("{B}/groups?limit=100&cursor=c2"),
            json!({ "data": [{ "id": "g2" }], "has_more": false }),
        ),
        get(
            &format!("{B}/groups/g2/users?limit=1000"),
            list(json!([{ "id": "u3", "email": "Kari@x.com" }])),
        ),
    ]);

    let grants = all_grants(&ChatGpt, &r.ctx).unwrap();

    let seen: Vec<(String, String, String)> = grants
        .iter()
        .map(|g| {
            let account = g.account.clone().unwrap_or_default();
            let resource = g.resource.clone().unwrap_or_default();

            (resource.kind, resource.external_id, account.email)
        })
        .collect();

    let row = |kind: &str, id: &str, email: &str| (kind.to_string(), id.to_string(), email.to_string());

    assert_eq!(
        seen,
        vec![
            row("workspace", WS, "ola@x.com"),
            row("group", "g1", "ola@x.com"),
            row("group", "g2", "kari@x.com"),
        ]
    );

    r.assert_all_used();
}

/// The conformance cycle on the recorded fixture: list, grant, verify,
/// revoke, verify.
#[test]
fn lifecycle() {
    let r = Run::from_fixture(HOSTS, CONFIG, fixture(DIR, "lifecycle"));

    let accounts = all_accounts(&ChatGpt, &r.ctx).unwrap();

    assert!(!accounts.is_empty());
    assert!(accounts.iter().all(|a| !a.external_id.is_empty()));

    let grants = all_grants(&ChatGpt, &r.ctx).unwrap();

    assert!(grants.iter().any(|g| {
        let resource = g.resource.clone().unwrap_or_default();

        resource.kind == "group" && resource.name == "Engineering"
    }));

    let res = grant(&r, by_email("kari@example.com"), workspace(), "member").unwrap();
    let granted = res.grant.unwrap();

    assert_eq!(res.outcome, Outcome::PendingAccept as i32);
    assert_eq!(granted.role, "member");
    assert!(verify(&r, &granted, Expectation::Present).matches);

    let revoked = revoke(&r, granted.clone()).unwrap();

    assert_eq!(revoked.outcome, Outcome::Applied as i32);
    assert!(verify(&r, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}
