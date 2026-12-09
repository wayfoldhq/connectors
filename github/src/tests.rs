//! Shapes follow docs.github.com/en/rest (2022-11-28).

use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, empty, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState, Outcome,
    ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::GitHub;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const ORG: &str = "acme-inc";
const API: &str = "https://api.github.com";

const HOSTS: &[&str] = &["api.github.com"];
const CONFIG: &[(&str, &str)] = &[("organization", ORG), ("installation_id", "12345678")];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, CONFIG, interactions)
}

fn from_fixture(name: &str) -> Run {
    Run::from_fixture(HOSTS, CONFIG, fixture(DIR, name))
}

fn url(path: &str) -> String {
    format!("{API}{path}")
}

/// The first page of a list.
fn page(path: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };

    format!("{path}{sep}per_page=100&page=1")
}

fn get(path: &str, body: Value) -> Interaction {
    expect("GET", &url(path), answer(200, body))
}

fn not_found(path: &str) -> Interaction {
    expect("GET", &url(path), answer(404, json!({ "message": "Not Found" })))
}

fn no_content(method: &str, path: &str) -> Interaction {
    expect(method, &url(path), empty(204))
}

fn graphql(body: Value) -> Interaction {
    expect("POST", &url("/graphql"), answer(200, body))
}

/// No single sign-on, and the App may not read verified-domain emails.
fn no_emails() -> Vec<Interaction> {
    vec![
        graphql(json!({ "data": { "organization": { "samlIdentityProvider": null } } })),
        graphql(json!({ "errors": [{ "message": "Resource not accessible by integration" }] })),
    ]
}

fn user(id: u64, login: &str) -> Value {
    json!({ "id": id, "login": login, "type": "User" })
}

fn membership(state: &str, role: &str) -> Value {
    json!({ "state": state, "role": role, "user": user(5551, "kari-dev") })
}

fn invitation(id: u64, login: Option<&str>, email: Option<&str>) -> Value {
    json!({ "id": id, "login": login, "email": email, "role": "direct_member" })
}

fn by_handle(handle: &str) -> AccountRef {
    AccountRef {
        handle: handle.into(),
        ..Default::default()
    }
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

fn organization() -> ResourceRef {
    resource("organization", ORG)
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

    GitHub.grant(&r.ctx, &req)
}

fn revoke(r: &Run, grant: &Grant) -> Result<RevokeResponse, Error> {
    let req = RevokeRequest {
        grant: Some(grant.clone()),
        ..Default::default()
    };

    GitHub.revoke(&r.ctx, &req)
}

fn verify(r: &Run, grant: &Grant, expectation: Expectation) -> VerifyResponse {
    let req = VerifyRequest {
        grant: Some(grant.clone()),
        expectation: expectation as i32,
        ..Default::default()
    };

    GitHub.verify(&r.ctx, &req).unwrap()
}

fn applied() -> RevokeResponse {
    RevokeResponse {
        outcome: Outcome::Applied as i32,
    }
}

// --- Organization ---------------------------------------------------------------

#[test]
fn invites_by_username_and_github_keeps_it_pending_until_accepted() {
    let r = run(vec![
        not_found(&format!("/orgs/{ORG}/memberships/kari-dev")),
        expect_body(
            "PUT",
            &url(&format!("/orgs/{ORG}/memberships/kari-dev")),
            json!({ "role": "member" }),
            answer(200, membership("pending", "member")),
        ),
    ]);

    let result = grant(&r, by_handle("kari-dev"), organization(), "member").unwrap();

    let account = AccountRef {
        external_id: "5551".into(),
        handle: "kari-dev".into(),
        ..Default::default()
    };

    assert_eq!(result.outcome(), Outcome::PendingAccept);
    assert_eq!(
        result.grant,
        Some(grant_of(account, organization(), "member", GrantState::Pending))
    );

    r.assert_all_used();
}

#[test]
fn a_linked_user_id_is_looked_up_to_its_username() {
    let r = run(vec![
        get("/user/5551", user(5551, "kari-dev")),
        get(
            &format!("/orgs/{ORG}/memberships/kari-dev"),
            membership("active", "admin"),
        ),
    ]);

    let account = AccountRef {
        external_id: "5551".into(),
        email: "kari@acme.example".into(),
        ..Default::default()
    };

    let result = grant(&r, account, organization(), "admin").unwrap();

    assert_eq!(result.outcome(), Outcome::NoChange);

    r.assert_all_used();
}

#[test]
fn invites_by_email_when_no_username_is_known() {
    let mut interactions = no_emails();
    interactions.push(get(&page(&format!("/orgs/{ORG}/invitations")), json!([])));
    interactions.push(expect_body(
        "POST",
        &url(&format!("/orgs/{ORG}/invitations")),
        json!({ "email": "new@acme.example", "role": "direct_member" }),
        answer(201, invitation(77, None, Some("new@acme.example"))),
    ));

    let r = run(interactions);
    let result = grant(&r, by_email("new@acme.example"), organization(), "member").unwrap();

    let account = AccountRef {
        external_id: "invitation:77".into(),
        email: "new@acme.example".into(),
        ..Default::default()
    };

    assert_eq!(result.outcome(), Outcome::PendingAccept);
    assert_eq!(
        result.grant,
        Some(grant_of(account, organization(), "member", GrantState::Pending))
    );

    r.assert_all_used();
}

#[test]
fn an_email_the_organization_vouches_for_finds_the_member() {
    let domains = json!({
        "data": { "organization": { "membersWithRole": {
            "pageInfo": { "hasNextPage": false, "endCursor": null },
            "nodes": [{ "login": "kari-dev", "organizationVerifiedDomainEmails": ["Kari@Acme.example"] }],
        } } },
    });

    let r = run(vec![
        graphql(json!({ "data": { "organization": { "samlIdentityProvider": null } } })),
        graphql(domains),
        get(
            &format!("/orgs/{ORG}/memberships/kari-dev"),
            membership("active", "member"),
        ),
        no_content("DELETE", &format!("/orgs/{ORG}/memberships/kari-dev")),
    ]);

    let g = grant_of(
        by_email("kari@acme.example"),
        organization(),
        "member",
        GrantState::Active,
    );

    assert_eq!(revoke(&r, &g).unwrap(), applied());

    r.assert_all_used();
}

#[test]
fn an_email_github_cant_place_is_a_task_for_a_person() {
    let mut interactions = no_emails();
    interactions.push(get(&page(&format!("/orgs/{ORG}/invitations")), json!([])));

    let r = run(interactions);
    let g = grant_of(
        by_email("gone@acme.example"),
        organization(),
        "member",
        GrantState::Active,
    );

    let err = revoke(&r, &g).unwrap_err();

    assert_eq!(err.code, Code::Unsupported);
    assert!(err.hint.unwrap_or_default().contains("wayfold people link"));
}

#[test]
fn cancels_an_email_invitation() {
    let mut interactions = no_emails();
    interactions.push(get(
        &page(&format!("/orgs/{ORG}/invitations")),
        json!([invitation(77, None, Some("new@acme.example"))]),
    ));
    interactions.push(no_content("DELETE", &format!("/orgs/{ORG}/invitations/77")));

    let r = run(interactions);

    let account = AccountRef {
        external_id: "invitation:77".into(),
        email: "new@acme.example".into(),
        ..Default::default()
    };

    let g = grant_of(account, organization(), "member", GrantState::Pending);

    assert_eq!(revoke(&r, &g).unwrap(), applied());

    r.assert_all_used();
}

/// The invitation is gone; `failed` is GitHub's list of failed invitations.
fn after_invitation(failed: Value) -> Run {
    let mut interactions = no_emails();
    interactions.push(get(&page(&format!("/orgs/{ORG}/invitations")), json!([])));
    interactions.push(get(&page(&format!("/orgs/{ORG}/failed_invitations")), failed));

    run(interactions)
}

#[test]
fn an_email_invitation_thats_gone_and_didnt_fail_was_accepted() {
    let account = AccountRef {
        external_id: "invitation:77".into(),
        email: "new@acme.example".into(),
        ..Default::default()
    };

    let g = grant_of(account, organization(), "member", GrantState::Pending);

    let seen = verify(&after_invitation(json!([])), &g, Expectation::Present);

    assert!(seen.matches);
    assert_eq!(seen.observed.unwrap().state(), GrantState::Active);

    let expired = verify(&after_invitation(json!([{ "id": 77 }])), &g, Expectation::Present);

    assert!(!expired.matches);
}

#[test]
fn a_recheck_by_email_alone_tells_accepted_from_failed() {
    let g = grant_of(
        by_email("new@acme.example"),
        organization(),
        "member",
        GrantState::Pending,
    );

    let seen = verify(&after_invitation(json!([])), &g, Expectation::Present);

    assert_eq!(seen.observed.unwrap().state(), GrantState::Active);

    let failed = json!([{ "id": 77, "email": "New@acme.example" }]);
    let expired = verify(&after_invitation(failed), &g, Expectation::Present);

    assert!(!expired.matches);
}

#[test]
fn a_different_role_on_a_pending_email_invitation_conflicts() {
    let mut interactions = no_emails();
    interactions.push(get(
        &page(&format!("/orgs/{ORG}/invitations")),
        json!([invitation(77, None, Some("new@acme.example"))]),
    ));

    let r = run(interactions);
    let err = grant(&r, by_email("new@acme.example"), organization(), "admin").unwrap_err();

    assert_eq!(err.code, Code::Conflict);
}

#[test]
fn refuses_other_organizations_and_unknown_levels() {
    let r = run(vec![]);

    let other = grant(&r, by_handle("kari-dev"), resource("organization", "other"), "member").unwrap_err();

    assert_eq!(other.code, Code::InvalidRequest);

    let level = grant(&r, by_handle("kari-dev"), organization(), "write").unwrap_err();

    assert!(level.message.contains("admin, member"), "{}", level.message);
}

// --- Teams ------------------------------------------------------------------------

fn backend() -> Value {
    json!({ "id": 31, "slug": "backend", "name": "Backend" })
}

#[test]
fn adds_a_member_to_a_team_named_by_its_name() {
    let r = run(vec![
        not_found(&format!("/orgs/{ORG}/teams/Backend")),
        get(
            &page(&format!("/orgs/{ORG}/teams")),
            json!([backend(), { "id": 32, "slug": "web", "name": "Web" }]),
        ),
        not_found(&format!("/orgs/{ORG}/teams/backend/memberships/kari-dev")),
        expect_body(
            "PUT",
            &url(&format!("/orgs/{ORG}/teams/backend/memberships/kari-dev")),
            json!({ "role": "maintainer" }),
            answer(200, json!({ "state": "active", "role": "maintainer" })),
        ),
    ]);

    let result = grant(&r, by_handle("kari-dev"), resource("team", "Backend"), "maintainer").unwrap();

    let team = ResourceRef {
        kind: "team".into(),
        external_id: "backend".into(),
        name: "Backend".into(),
    };

    assert_eq!(result.outcome(), Outcome::Applied);
    assert_eq!(
        result.grant,
        Some(grant_of(by_handle("kari-dev"), team, "maintainer", GrantState::Active))
    );

    r.assert_all_used();
}

#[test]
fn teams_need_a_username() {
    let mut interactions = vec![get(&format!("/orgs/{ORG}/teams/backend"), backend())];
    interactions.extend(no_emails());

    let r = run(interactions);
    let err = grant(&r, by_email("new@acme.example"), resource("team", "backend"), "member").unwrap_err();

    assert_eq!(err.code, Code::Unsupported);
    assert!(err.hint.unwrap_or_default().contains("wayfold people link"));
}

#[test]
fn removes_from_a_team_and_verify_sees_it() {
    let r = run(vec![
        get(&format!("/orgs/{ORG}/teams/backend"), backend()),
        get(
            &format!("/orgs/{ORG}/teams/backend/memberships/kari-dev"),
            json!({ "state": "active", "role": "member" }),
        ),
        no_content("DELETE", &format!("/orgs/{ORG}/teams/backend/memberships/kari-dev")),
        get(&format!("/orgs/{ORG}/teams/backend"), backend()),
        not_found(&format!("/orgs/{ORG}/teams/backend/memberships/kari-dev")),
    ]);

    let g = grant_of(
        by_handle("kari-dev"),
        resource("team", "backend"),
        "member",
        GrantState::Active,
    );

    assert_eq!(revoke(&r, &g).unwrap(), applied());
    assert!(verify(&r, &g, Expectation::Absent).matches);

    r.assert_all_used();
}

// --- Repositories -----------------------------------------------------------------

fn repo() -> Value {
    json!({ "id": 7, "name": "api", "owner": { "login": ORG } })
}

fn collaborators(list: Value) -> Interaction {
    get(
        &page(&format!("/repos/{ORG}/api/collaborators?affiliation=direct")),
        list,
    )
}

fn repo_invitations(list: Value) -> Interaction {
    get(&page(&format!("/repos/{ORG}/api/invitations")), list)
}

fn collaborator(id: u64, login: &str, role: &str) -> Value {
    json!({ "id": id, "login": login, "type": "User", "role_name": role })
}

#[test]
fn gives_a_member_write_access_as_push() {
    let r = run(vec![
        get(&format!("/repos/{ORG}/api"), repo()),
        collaborators(json!([collaborator(1001, "sten-acme", "admin")])),
        repo_invitations(json!([])),
        expect_body(
            "PUT",
            &url(&format!("/repos/{ORG}/api/collaborators/kari-dev")),
            json!({ "permission": "push" }),
            empty(204),
        ),
    ]);

    let result = grant(&r, by_handle("kari-dev"), resource("repository", "api"), "write").unwrap();

    let api = ResourceRef {
        kind: "repository".into(),
        external_id: "api".into(),
        name: "api".into(),
    };

    assert_eq!(result.outcome(), Outcome::Applied);
    assert_eq!(
        result.grant,
        Some(grant_of(by_handle("kari-dev"), api, "write", GrantState::Active))
    );

    r.assert_all_used();
}

#[test]
fn someone_outside_the_organization_gets_an_invitation() {
    let r = run(vec![
        get(&format!("/repos/{ORG}/api"), repo()),
        collaborators(json!([])),
        repo_invitations(json!([])),
        expect(
            "PUT",
            &url(&format!("/repos/{ORG}/api/collaborators/outside-dev")),
            answer(
                201,
                json!({ "id": 900, "invitee": user(8, "outside-dev"), "permissions": "read" }),
            ),
        ),
    ]);

    let result = grant(&r, by_handle("outside-dev"), resource("repository", "api"), "read").unwrap();

    assert_eq!(result.outcome(), Outcome::PendingAccept);
    assert_eq!(result.grant.unwrap().state(), GrantState::Pending);
}

#[test]
fn the_same_repository_level_is_no_change_and_verify_sees_it() {
    let r = run(vec![
        get(&format!("/repos/{ORG}/api"), repo()),
        collaborators(json!([collaborator(5551, "kari-dev", "maintain")])),
        get(&format!("/repos/{ORG}/api"), repo()),
        collaborators(json!([collaborator(5551, "kari-dev", "maintain")])),
    ]);

    let result = grant(&r, by_handle("kari-dev"), resource("repository", "api"), "maintain").unwrap();

    assert_eq!(result.outcome(), Outcome::NoChange);
    assert!(verify(&r, &result.grant.unwrap(), Expectation::Present).matches);
}

#[test]
fn removes_a_collaborator_and_a_repository_elsewhere_is_not_found() {
    let r = run(vec![
        get(&format!("/repos/{ORG}/api"), repo()),
        collaborators(json!([collaborator(5551, "kari-dev", "write")])),
        no_content("DELETE", &format!("/repos/{ORG}/api/collaborators/kari-dev")),
        not_found(&format!("/repos/{ORG}/secret")),
    ]);

    let api = grant_of(
        by_handle("kari-dev"),
        resource("repository", "api"),
        "write",
        GrantState::Active,
    );
    let secret = grant_of(
        by_handle("kari-dev"),
        resource("repository", "secret"),
        "write",
        GrantState::Active,
    );

    assert_eq!(revoke(&r, &api).unwrap(), applied());
    assert_eq!(revoke(&r, &secret).unwrap_err().code, Code::NotFound);

    r.assert_all_used();
}

// --- Listing and fixtures -----------------------------------------------------------

#[test]
fn sync_lists_members_invitations_and_teams_with_vouched_emails() {
    let r = from_fixture("sync");
    let grants = all_grants(&GitHub, &r.ctx).unwrap();

    let seen: Vec<(String, String, String, String, GrantState)> = grants
        .iter()
        .map(|g| {
            let account = g.account.clone().unwrap_or_default();
            let who = if account.handle.is_empty() {
                account.external_id
            } else {
                account.handle
            };

            (
                g.resource.clone().unwrap_or_default().kind,
                who,
                account.email,
                g.role.clone(),
                g.state(),
            )
        })
        .collect();

    let row = |kind: &str, who: &str, email: &str, role: &str, state| {
        (
            kind.to_string(),
            who.to_string(),
            email.to_string(),
            role.to_string(),
            state,
        )
    };

    assert_eq!(
        seen,
        vec![
            row(
                "organization",
                "sten-acme",
                "sten@acme.example",
                "admin",
                GrantState::Active
            ),
            row("organization", "ola-codes", "", "member", GrantState::Active),
            row(
                "organization",
                "kari-dev",
                "kari@acme.example",
                "member",
                GrantState::Active
            ),
            row("organization", "new-hire", "", "member", GrantState::Pending),
            row(
                "organization",
                "invitation:78",
                "contractor@elsewhere.example",
                "member",
                GrantState::Pending
            ),
            row(
                "team",
                "sten-acme",
                "sten@acme.example",
                "maintainer",
                GrantState::Active
            ),
            row("team", "kari-dev", "kari@acme.example", "member", GrantState::Active),
        ]
    );

    r.assert_all_used();
}

#[test]
fn an_installation_token_belongs_to_no_one() {
    let r = run(vec![]);
    let me = GitHub.who_am_i(&r.ctx).unwrap();

    assert!(!me.personal);
    assert!(me.account.is_none());
}

#[test]
fn invites_by_email_then_sees_it_pending_then_accepted() {
    let onboard = from_fixture("onboard");
    let result = grant(&onboard, by_email("new.hire@acme.example"), organization(), "member").unwrap();
    let invited = result.grant.unwrap();

    assert_eq!(result.outcome, Outcome::PendingAccept as i32);
    assert_eq!(
        verify(&onboard, &invited, Expectation::Present)
            .observed
            .unwrap()
            .state(),
        GrantState::Pending
    );

    onboard.assert_all_used();

    let accepted = from_fixture("accepted");
    let seen = verify(&accepted, &invited, Expectation::Present);

    assert!(seen.matches);
    assert_eq!(seen.observed.unwrap().state(), GrantState::Active);

    accepted.assert_all_used();
}

#[test]
fn once_linked_offboarding_removes_the_member() {
    let r = from_fixture("offboard");

    let account = AccountRef {
        email: "new.hire@acme.example".into(),
        handle: "new-hire".into(),
        ..Default::default()
    };

    let g = grant_of(account, organization(), "member", GrantState::Active);

    assert_eq!(revoke(&r, &g).unwrap(), applied());
    assert!(verify(&r, &g, Expectation::Absent).matches);

    r.assert_all_used();
}

#[test]
fn the_lifecycle_fixture_replays() {
    let r = from_fixture("lifecycle");

    assert!(!all_accounts(&GitHub, &r.ctx).unwrap().is_empty());
    assert!(!all_grants(&GitHub, &r.ctx).unwrap().is_empty());

    let result = grant(&r, by_handle("kari-dev"), organization(), "member").unwrap();
    let granted = result.grant.unwrap();

    assert!(verify(&r, &granted, Expectation::Present).matches);
    assert_eq!(revoke(&r, &granted).unwrap(), applied());
    assert!(verify(&r, &granted, Expectation::Absent).matches);

    r.assert_all_used();
}
