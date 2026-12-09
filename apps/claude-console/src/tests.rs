//! Ported from the TypeScript connector's tests, with the same fixtures.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use wayfold_connector::pb::{HttpRequest, HttpResponse};
use wayfold_connector::replay::{Fixture, Interaction, Replay};
use wayfold_connector::testing::{Run, call_context, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, Code, Connector, Ctx, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState, Outcome,
    ResourceRef, Result, RevokeRequest, RevokeResponse, Transport, VerifyRequest, VerifyResponse, all_accounts,
    all_grants,
};

use crate::ClaudeConsole;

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
    resource("organization", "claude-console")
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

fn grant(ctx: &Ctx, account: AccountRef, resource: ResourceRef, role: &str) -> Result<GrantResponse> {
    let req = GrantRequest {
        grant: Some(grant_of(account, resource, role, GrantState::Unspecified)),
        ..Default::default()
    };

    ClaudeConsole.grant(ctx, &req)
}

fn revoke(ctx: &Ctx, grant: &Grant) -> Result<RevokeResponse> {
    let req = RevokeRequest {
        grant: Some(grant.clone()),
        ..Default::default()
    };

    ClaudeConsole.revoke(ctx, &req)
}

fn verify(ctx: &Ctx, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    ClaudeConsole.verify(ctx, &req).unwrap()
}

fn outcome(res: &GrantResponse) -> Outcome {
    Outcome::try_from(res.outcome).unwrap()
}

fn revoke_outcome(res: &RevokeResponse) -> Outcome {
    Outcome::try_from(res.outcome).unwrap()
}

/// Replays interactions and keeps every request it was sent.
struct Recording {
    replay: Replay,
    seen: RefCell<Vec<HttpRequest>>,
}

impl Transport for Recording {
    fn round_trip(&self, req: HttpRequest) -> Result<HttpResponse> {
        self.seen.borrow_mut().push(req.clone());
        self.replay.round_trip(req)
    }
}

#[test]
fn sends_anthropic_version_and_the_key_as_x_api_key() {
    let interactions = vec![
        get("/users?limit=1000&email=ola@x.com", list(json!([]))),
        get(
            "/invites?limit=1000&email=ola@x.com&statuses[]=pending",
            list(json!([])),
        ),
    ];

    let fixture = Fixture {
        source: "inline".into(),
        interactions,
    };

    let recording = Rc::new(Recording {
        replay: Replay::new(fixture, HOSTS),
        seen: RefCell::new(Vec::new()),
    });

    let ctx = Ctx::new(Some(call_context(&[], None)), recording.clone(), None);

    revoke(
        &ctx,
        &grant_of(by_email("ola@x.com"), org(), "user", GrantState::Active),
    )
    .unwrap();

    let seen = recording.seen.borrow();

    assert_eq!(seen.len(), 2);

    for req in seen.iter() {
        let version = req.headers.iter().find(|h| h.name == "anthropic-version");

        assert_eq!(version.map(|h| h.value.as_str()), Some("2023-06-01"));
    }

    // The host injects the key; the manifest says where.
    let manifest = include_str!("../manifest.yaml");

    assert!(manifest.contains("header: x-api-key"));
    assert!(manifest.contains("prefix: \"\""));
}

#[test]
fn invites_with_a_role_and_admin_cant_be_assigned() {
    let r = run(vec![
        get("/users?limit=1000&email=kari@x.com", list(json!([]))),
        get(
            "/invites?limit=1000&email=kari@x.com&statuses[]=pending",
            list(json!([])),
        ),
        expect_body(
            "POST",
            &format!("{B}/invites"),
            json!({ "email": "kari@x.com", "role": "developer" }),
            answer(
                200,
                json!({ "type": "invite", "id": "invite_9", "email": "kari@x.com", "role": "developer", "status": "pending" }),
            ),
        ),
    ]);

    let res = grant(&r.ctx, by_email("kari@x.com"), org(), "developer").unwrap();

    assert_eq!(outcome(&res), Outcome::PendingAccept);

    let err: Error = grant(&r.ctx, by_email("kari@x.com"), org(), "admin").unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
    r.assert_all_used();
}

#[test]
fn removing_an_admin_points_to_the_console() {
    let body = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "Cannot remove a member with the admin role" } });

    let r = run(vec![
        get(
            "/users?limit=1000&email=sten@x.com",
            list(json!([{ "id": "u1", "email": "sten@x.com", "role": "admin" }])),
        ),
        expect("DELETE", &format!("{B}/users/u1"), answer(400, body)),
    ]);

    let err = revoke(
        &r.ctx,
        &grant_of(by_email("sten@x.com"), org(), "admin", GrantState::Active),
    )
    .unwrap_err();

    assert_eq!(err.code, Code::PermissionDenied);
    assert!(err.hint.unwrap().contains("Claude Console"));
}

#[test]
fn cancels_a_pending_invitation() {
    let r = run(vec![
        get("/users?limit=1000&email=kari@x.com", list(json!([]))),
        get(
            "/invites?limit=1000&email=kari@x.com&statuses[]=pending",
            list(json!([{ "id": "invite_9", "email": "kari@x.com", "role": "user", "status": "pending" }])),
        ),
        expect(
            "DELETE",
            &format!("{B}/invites/invite_9"),
            answer(200, json!({ "type": "invite_deleted", "id": "invite_9" })),
        ),
    ]);

    let res = revoke(
        &r.ctx,
        &grant_of(by_email("kari@x.com"), org(), "user", GrantState::Pending),
    )
    .unwrap();

    assert_eq!(revoke_outcome(&res), Outcome::Applied);
    r.assert_all_used();
}

#[test]
fn sync_lists_members_pending_invitations_and_workspace_roles_skipping_archived_workspaces() {
    let r = from_fixture("sync");

    let grants = all_grants(&ClaudeConsole, &r.ctx).unwrap();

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

    let org = "Claude Console organization";

    assert_eq!(
        rows,
        vec![
            row("organization", org, "sten@acme.example", "admin", GrantState::Active),
            row("organization", org, "ola@acme.example", "developer", GrantState::Active),
            row("organization", org, "bo@acme.example", "billing", GrantState::Active),
            row(
                "organization",
                org,
                "new.dev@acme.example",
                "developer",
                GrantState::Pending
            ),
            row(
                "workspace",
                "Backend",
                "sten@acme.example",
                "workspace_admin",
                GrantState::Active
            ),
            row(
                "workspace",
                "Backend",
                "ola@acme.example",
                "workspace_developer",
                GrantState::Active
            ),
            row(
                "workspace",
                "Data",
                "sten@acme.example",
                "workspace_admin",
                GrantState::Active
            ),
            row(
                "workspace",
                "Data",
                "bo@acme.example",
                "workspace_billing",
                GrantState::Active
            ),
        ]
    );

    r.assert_all_used();
}

#[test]
fn the_lifecycle_fixture_replays() {
    let r = from_fixture("lifecycle");
    let backend = resource("workspace", "wrkspc_01Backend");

    assert!(!all_accounts(&ClaudeConsole, &r.ctx).unwrap().is_empty());
    assert!(!all_grants(&ClaudeConsole, &r.ctx).unwrap().is_empty());

    let res = grant(&r.ctx, by_email("ola@example.com"), backend, "workspace_developer").unwrap();
    let granted = res.grant.clone().unwrap();

    assert_eq!(outcome(&res), Outcome::Applied);
    assert!(verify(&r.ctx, &granted, Expectation::Present).matches);
    assert_eq!(revoke_outcome(&revoke(&r.ctx, &granted).unwrap()), Outcome::Applied);
    assert!(verify(&r.ctx, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}
