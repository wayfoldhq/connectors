//! Example answers written from Linear's GraphQL schema, not recorded:
//! replace them with a recording from a real workspace when there is one.

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect_body, json as answer};
use wayfold_connector::{AccountStatus, Code, Connector, GrantState, all_accounts, all_grants};

use crate::graphql::ENDPOINT;
use crate::{INVITES, Linear, PAGE_SIZE, TEAMS, USERS};

const HOSTS: &[&str] = &["api.linear.app"];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[], interactions)
}

fn post(query: &str, after: Option<&str>, data: Value) -> Interaction {
    let body = json!({ "query": query, "variables": { "first": PAGE_SIZE, "after": after } });

    expect_body("POST", ENDPOINT, body, answer(200, json!({ "data": data })))
}

fn page(nodes: Vec<Value>, next: Option<&str>) -> Value {
    json!({ "nodes": nodes, "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next } })
}

const WORKSPACE: &str = "6a7c0b8e-0000-4000-8000-000000000001";

fn organization() -> Value {
    json!({ "id": WORKSPACE, "name": "Acme" })
}

fn user(id: &str, name: &str, email: &str, flags: &[&str], active: bool) -> Value {
    let flag = |f: &str| flags.contains(&f);

    json!({
        "id": id,
        "name": name,
        "displayName": name.split(' ').next().unwrap_or_default().to_lowercase(),
        "email": email,
        "active": active,
        "admin": flag("admin") || flag("owner"),
        "owner": flag("owner"),
        "guest": flag("guest"),
        "app": flag("app"),
    })
}

fn invite(id: &str, email: &str, role: &str, accepted: bool) -> Value {
    let accepted_at = if accepted {
        json!("2026-11-02T09:00:00.000Z")
    } else {
        Value::Null
    };

    json!({ "id": id, "email": email, "role": role, "acceptedAt": accepted_at })
}

fn users_pages() -> Vec<Interaction> {
    vec![
        post(
            USERS,
            None,
            json!({
                "organization": organization(),
                "users": page(vec![
                    user("u1", "Sten Owner", "sten@acme.com", &["owner"], true),
                    user("u2", "Ola Nordmann", "ola@acme.com", &[], true),
                ], Some("c1")),
            }),
        ),
        post(
            USERS,
            Some("c1"),
            json!({
                "organization": organization(),
                "users": page(vec![
                    user("u3", "Kari Guest", "kari@partner.example", &["guest"], true),
                    user("u4", "Gone Person", "gone@acme.com", &["admin"], false),
                    user("u5", "GitHub", "github@linear.app", &["app"], true),
                ], None),
            }),
        ),
    ]
}

fn invites_page() -> Interaction {
    post(
        INVITES,
        None,
        json!({
            "organization": organization(),
            "organizationInvites": page(vec![
                invite("i1", "new.hire@acme.com", "user", false),
                invite("i2", "ola@acme.com", "user", true),
                invite("i3", "boss@acme.com", "admin", false),
            ], None),
        }),
    )
}

fn teams_page() -> Interaction {
    post(
        TEAMS,
        None,
        json!({
            "teamMemberships": page(vec![
                json!({ "owner": true, "team": { "id": "t1", "name": "Platform" }, "user": { "id": "u2", "email": "ola@acme.com" } }),
                json!({ "owner": false, "team": { "id": "t2", "name": "Design" }, "user": { "id": "u3", "email": "kari@partner.example" } }),
            ], None),
        }),
    )
}

#[test]
fn lists_users_then_pending_invitations() {
    let mut interactions = users_pages();
    interactions.push(invites_page());

    let r = run(interactions);
    let accounts = all_accounts(&Linear, &r.ctx).unwrap();

    let got: Vec<(&str, &str, &str, AccountStatus)> = accounts
        .iter()
        .map(|a| (a.email.as_str(), a.display_name.as_str(), a.handle.as_str(), a.status()))
        .collect();

    assert_eq!(
        got,
        vec![
            ("sten@acme.com", "Sten Owner", "sten", AccountStatus::Active),
            ("ola@acme.com", "Ola Nordmann", "ola", AccountStatus::Active),
            ("kari@partner.example", "Kari Guest", "kari", AccountStatus::Active),
            ("gone@acme.com", "Gone Person", "gone", AccountStatus::Suspended),
            ("github@linear.app", "GitHub", "github", AccountStatus::Active),
            // The accepted invitation for ola@ is left out.
            ("new.hire@acme.com", "", "", AccountStatus::Invited),
            ("boss@acme.com", "", "", AccountStatus::Invited),
        ]
    );

    r.assert_all_used();
}

#[test]
fn grants_are_workspace_roles_then_teams() {
    let mut interactions = users_pages();
    interactions.push(invites_page());
    interactions.push(teams_page());

    let r = run(interactions);
    let grants = all_grants(&Linear, &r.ctx).unwrap();

    let got: Vec<(String, String, String, String, GrantState)> = grants
        .iter()
        .map(|g| {
            let resource = g.resource.clone().unwrap();

            (
                g.account.clone().unwrap().email,
                resource.kind,
                resource.name,
                g.role.clone(),
                g.state(),
            )
        })
        .collect();

    let row = |email: &str, kind: &str, name: &str, role: &str, state: GrantState| {
        (
            email.to_string(),
            kind.to_string(),
            name.to_string(),
            role.to_string(),
            state,
        )
    };

    assert_eq!(
        got,
        vec![
            row("sten@acme.com", "workspace", "Acme", "owner", GrantState::Active),
            row("ola@acme.com", "workspace", "Acme", "member", GrantState::Active),
            row("kari@partner.example", "workspace", "Acme", "guest", GrantState::Active),
            row("gone@acme.com", "workspace", "Acme", "admin", GrantState::Active),
            row("github@linear.app", "workspace", "Acme", "app", GrantState::Active),
            row("new.hire@acme.com", "workspace", "Acme", "member", GrantState::Pending),
            row("boss@acme.com", "workspace", "Acme", "admin", GrantState::Pending),
            row("ola@acme.com", "team", "Platform", "owner", GrantState::Active),
            row("kari@partner.example", "team", "Design", "member", GrantState::Active),
        ]
    );

    assert_eq!(grants[0].resource.clone().unwrap().external_id, WORKSPACE);

    r.assert_all_used();
}

#[test]
fn an_error_with_http_200_fails_the_call() {
    let body = json!({ "query": USERS, "variables": { "first": PAGE_SIZE, "after": null } });
    let errors = json!({ "errors": [{ "message": "Rate limit exceeded", "extensions": { "code": "RATELIMITED" } }] });

    let r = run(vec![expect_body("POST", ENDPOINT, body, answer(200, errors))]);
    let err = Linear.list_accounts(&r.ctx, &[]).unwrap_err();

    assert!(matches!(err.code, Code::RateLimited), "{err:?}");
    assert!(err.message.contains("Rate limit exceeded"));
}

#[test]
fn a_bad_key_is_unauthenticated_with_a_hint() {
    let body = json!({ "query": USERS, "variables": { "first": PAGE_SIZE, "after": null } });
    // As Linear answered a made-up key on 2026-12-10.
    let errors = json!({ "errors": [{ "message": "Authentication required, not authenticated", "extensions": { "type": "authentication error", "code": "AUTHENTICATION_ERROR", "statusCode": 401 } }] });

    let r = run(vec![expect_body("POST", ENDPOINT, body, answer(401, errors))]);
    let err = Linear.list_accounts(&r.ctx, &[]).unwrap_err();

    assert!(matches!(err.code, Code::Unauthenticated), "{err:?}");
    assert_eq!(err.status, Some(401));
    assert!(err.hint.unwrap().contains("Personal API keys"));
}

#[test]
fn who_am_i_is_the_key_owner() {
    let body = json!({ "query": "query Me { viewer { id email } }", "variables": {} });
    let data = json!({ "data": { "viewer": { "id": "u1", "email": "sten@acme.com" } } });

    let r = run(vec![expect_body("POST", ENDPOINT, body, answer(200, data))]);
    let me = Linear.who_am_i(&r.ctx).unwrap();

    assert_eq!(me.account.unwrap().email, "sten@acme.com");
    assert!(me.personal);
}
