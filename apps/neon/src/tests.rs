use serde_json::{Value, json};
use wayfold_connector::replay::Interaction;
use wayfold_connector::testing::{Run, expect, expect_body, fixture, json as answer};
use wayfold_connector::{
    AccountRef, AccountStatus, Code, Connector, Error, Expectation, Grant, GrantRequest, GrantResponse, GrantState,
    Outcome, ResourceRef, RevokeRequest, RevokeResponse, VerifyRequest, VerifyResponse, all_accounts, all_grants,
};

use crate::Neon;

/// The connector's folder: manifest, fixtures, scenario.
const DIR: &str = env!("CARGO_MANIFEST_DIR");

const ORG: &str = "org-morning-bread-81040908";
const BASE: &str = "https://console.neon.tech/api/v2/organizations/org-morning-bread-81040908";
const PROJECTS: &str = "https://console.neon.tech/api/v2/projects";
const PROJECT: &str = "small-sound-12345678";

const HOSTS: &[&str] = &["console.neon.tech"];
const CONFIG: &[(&str, &str)] = &[("org_id", ORG)];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, CONFIG, interactions)
}

fn from_fixture(name: &str) -> Run {
    Run::from_fixture(HOSTS, CONFIG, fixture(DIR, name))
}

fn member(id: &str, email: &str, role: &str, extra: Value) -> Value {
    let mut user = json!({ "email": email });

    if let (Some(user), Some(extra)) = (user.as_object_mut(), extra.as_object()) {
        user.extend(extra.clone());
    }

    json!({ "member": { "id": id, "user_id": format!("u-{id}"), "org_id": ORG, "role": role }, "user": user })
}

fn invitation(id: &str, email: &str, role: &str) -> Value {
    json!({ "id": id, "email": email, "org_id": ORG, "role": role })
}

fn get_members(cursor: &str, next: &str, members: Vec<Value>) -> Interaction {
    let mut url = format!("{BASE}/members?limit=100");

    if !cursor.is_empty() {
        url.push_str(&format!("&cursor={cursor}"));
    }

    let pagination = if next.is_empty() {
        json!({})
    } else {
        json!({ "next": next })
    };

    expect(
        "GET",
        &url,
        answer(200, json!({ "members": members, "pagination": pagination })),
    )
}

fn get_invitations(invitations: Vec<Value>) -> Interaction {
    expect(
        "GET",
        &format!("{BASE}/invitations"),
        answer(200, json!({ "invitations": invitations })),
    )
}

fn organization() -> ResourceRef {
    ResourceRef {
        kind: "organization".into(),
        external_id: ORG.into(),
        name: String::new(),
    }
}

fn project() -> ResourceRef {
    ResourceRef {
        kind: "project".into(),
        external_id: PROJECT.into(),
        name: String::new(),
    }
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn org_grant(email: &str, role: &str) -> Grant {
    Grant {
        account: Some(by_email(email)),
        resource: Some(organization()),
        role: role.into(),
        ..Default::default()
    }
}

fn grant(r: &Run, want: Grant) -> Result<GrantResponse, Error> {
    Neon.grant(
        &r.ctx,
        &GrantRequest {
            grant: Some(want),
            ..Default::default()
        },
    )
}

fn revoke(r: &Run, g: Grant) -> Result<RevokeResponse, Error> {
    Neon.revoke(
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

    Neon.verify(&r.ctx, &req).unwrap()
}

#[test]
fn pages_through_members_and_skips_accepted_invitations() {
    let r = run(vec![
        get_invitations(vec![
            invitation("i1", "kari@example.com", "viewer"),
            invitation("i2", "ola@example.com", "editor"),
        ]),
        get_members("", "c2", vec![member("m1", "sten@example.com", "admin", json!({}))]),
        get_members(
            "c2",
            "",
            vec![member(
                "m2",
                "Ola@Example.com",
                "editor",
                json!({ "deactivated_at": "2026-09-01T00:00:00Z" }),
            )],
        ),
    ]);

    let accounts = all_accounts(&Neon, &r.ctx).unwrap();
    let got: Vec<(String, String, AccountStatus)> = accounts
        .iter()
        .map(|a| (a.external_id.clone(), a.email.clone(), a.status()))
        .collect();

    assert_eq!(
        got,
        vec![
            ("m1".into(), "sten@example.com".into(), AccountStatus::Active),
            ("m2".into(), "Ola@Example.com".into(), AccountStatus::Suspended),
            ("i1".into(), "kari@example.com".into(), AccountStatus::Invited),
        ]
    );

    r.assert_all_used();
}

#[test]
fn stops_on_a_repeating_cursor() {
    let m = member("m1", "sten@example.com", "admin", json!({}));
    let r = run(vec![
        get_invitations(vec![]),
        get_members("", "same", vec![m.clone()]),
        get_members("same", "same", vec![m]),
    ]);

    let err = all_grants(&Neon, &r.ctx).unwrap_err();

    assert!(err.message.contains("same members cursor"), "{err}");
}

#[test]
fn invites_a_new_person() {
    let r = run(vec![
        get_members("", "", vec![member("m1", "sten@example.com", "admin", json!({}))]),
        get_invitations(vec![]),
        expect_body(
            "POST",
            &format!("{BASE}/invitations"),
            json!({ "invitations": [{ "email": "kari@example.com", "role": "editor" }] }),
            answer(
                200,
                json!({ "invitations": [invitation("i9", "kari@example.com", "editor")] }),
            ),
        ),
    ]);

    let res = grant(&r, org_grant("kari@example.com", "editor")).unwrap();
    let granted = res.grant.clone().unwrap();

    assert_eq!(res.outcome(), Outcome::PendingAccept);
    assert_eq!(granted.account.clone().unwrap().external_id, "i9");
    assert_eq!(granted.state(), GrantState::Pending);

    let log = r.log();

    assert_eq!(log.len(), 1);
    assert_eq!(log[0].message, "invited member");

    r.assert_all_used();
}

#[test]
fn granting_an_existing_role_is_a_no_op() {
    let r = run(vec![get_members(
        "",
        "",
        vec![member("m1", "sten@example.com", "admin", json!({}))],
    )]);

    let res = grant(&r, org_grant("STEN@example.com", "admin")).unwrap();

    assert_eq!(res.outcome(), Outcome::NoChange);
}

#[test]
fn a_matching_pending_invitation_is_a_no_op_and_a_different_role_conflicts() {
    let setup = || {
        run(vec![
            get_members("", "", vec![]),
            get_invitations(vec![invitation("i1", "kari@example.com", "viewer")]),
        ])
    };

    let res = grant(&setup(), org_grant("kari@example.com", "viewer")).unwrap();

    assert_eq!(res.outcome(), Outcome::NoChange);

    let err = grant(&setup(), org_grant("kari@example.com", "admin")).unwrap_err();

    assert_eq!(err.code, Code::Conflict);
}

#[test]
fn an_organization_key_that_cannot_invite_gets_a_hint() {
    let r = run(vec![
        get_members("", "", vec![]),
        get_invitations(vec![]),
        expect(
            "POST",
            &format!("{BASE}/invitations"),
            answer(
                403,
                json!({ "code": "", "message": "action is not allowed for organization API keys" }),
            ),
        ),
    ]);

    let err = grant(&r, org_grant("kari@example.com", "editor")).unwrap_err();

    assert_eq!(err.code, Code::PermissionDenied);
    assert!(err.hint.unwrap().contains("personal API key"));
}

#[test]
fn an_organization_key_gets_the_hint_when_neon_answers_404() {
    let message = "This endpoint requires a personal API key. Organization API keys are not supported.";

    let r = run(vec![
        get_members("", "", vec![member("m1", "sten@example.com", "admin", json!({}))]),
        get_invitations(vec![]),
        expect(
            "POST",
            &format!("{BASE}/invitations"),
            answer(404, json!({ "code": "", "message": message })),
        ),
    ]);

    let err = grant(&r, org_grant("kari@example.com", "editor")).unwrap_err();

    assert!(err.hint.unwrap().contains("personal API key of an organization admin"));
}

#[test]
fn revoking_a_pending_invitation_is_unsupported() {
    let r = run(vec![
        get_members("", "", vec![]),
        get_invitations(vec![invitation("i1", "kari@example.com", "viewer")]),
    ]);

    let err = revoke(&r, org_grant("kari@example.com", "viewer")).unwrap_err();

    assert_eq!(err.code, Code::Unsupported);
    assert!(err.hint.is_some());
}

#[test]
fn revoking_someone_who_is_not_there_is_a_no_op() {
    let r = run(vec![get_members("", "", vec![]), get_invitations(vec![])]);

    let res = revoke(&r, org_grant("gone@example.com", "viewer")).unwrap();

    assert_eq!(res.outcome(), Outcome::NoChange);
}

#[test]
fn refuses_other_organizations() {
    let r = run(vec![]);
    let mut other = org_grant("kari@example.com", "viewer");

    other.resource = Some(ResourceRef {
        kind: "organization".into(),
        external_id: "org-other".into(),
        name: String::new(),
    });

    let err = grant(&r, other).unwrap_err();

    assert_eq!(err.code, Code::InvalidRequest);
}

#[test]
fn rejects_malformed_responses() {
    let r = run(vec![
        get_invitations(vec![]),
        expect(
            "GET",
            &format!("{BASE}/members?limit=100"),
            answer(200, json!({ "members": [{ "member": { "id": 1 } }] })),
        ),
    ]);

    let err = all_grants(&Neon, &r.ctx).unwrap_err();

    assert!(err.message.contains("Unexpected response"), "{err}");
}

#[test]
fn onboarding_invites_and_verify_sees_the_pending_invitation() {
    let r = from_fixture("onboard");

    let res = grant(&r, org_grant("new.hire@example.com", "editor")).unwrap();

    assert_eq!(res.outcome(), Outcome::PendingAccept);

    let verified = verify(&r, res.grant.unwrap(), Expectation::Present);

    assert!(verified.matches);
    assert_eq!(verified.observed.unwrap().state(), GrantState::Pending);

    r.assert_all_used();
}

#[test]
fn after_the_invitation_is_accepted_verify_sees_an_active_member() {
    let r = from_fixture("accepted");
    let mut pending = org_grant("new.hire@example.com", "editor");

    pending.state = GrantState::Pending as i32;

    let verified = verify(&r, pending, Expectation::Present);

    assert!(verified.matches);
    assert_eq!(verified.observed.unwrap().state(), GrantState::Active);

    r.assert_all_used();
}

#[test]
fn offboarding_removes_the_member_and_verify_sees_them_gone() {
    let r = from_fixture("offboard");
    let g = org_grant("new.hire@example.com", "editor");

    let res = revoke(&r, g.clone()).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);
    assert!(verify(&r, g, Expectation::Absent).matches);

    r.assert_all_used();
}

#[test]
fn sync_lists_members_invitations_and_project_shares() {
    let r = from_fixture("sync");

    let grants = all_grants(&Neon, &r.ctx).unwrap();
    let got: Vec<(String, String, String, GrantState)> = grants
        .iter()
        .map(|g| {
            let resource = g.resource.clone().unwrap();
            let on = format!("{} {}", resource.kind, resource.name).trim().to_string();

            (g.account.clone().unwrap().email, on, g.role.clone(), g.state())
        })
        .collect();

    let row = |email: &str, on: &str, role: &str, state: GrantState| (email.into(), on.into(), role.into(), state);

    assert_eq!(
        got,
        vec![
            row("sten@example.com", "organization", "admin", GrantState::Active),
            row("new.hire@example.com", "organization", "editor", GrantState::Active),
            row(
                "contractor@elsewhere.example",
                "organization",
                "viewer",
                GrantState::Active
            ),
            row("kari@example.com", "organization", "viewer", GrantState::Pending),
            // Roles granted on api itself. sten's admin access comes with the
            // organization role, so it isn't a grant of its own.
            row("new.hire@example.com", "project api", "admin", GrantState::Active),
            row(
                "contractor@elsewhere.example",
                "project api",
                "editor",
                GrantState::Active
            ),
            // The older sharing: the revoked share is left out, and web is
            // shared with no one.
            row(
                "new.hire@example.com",
                "project api",
                "collaborator",
                GrantState::Active
            ),
            row(
                "outside@agency.example",
                "project api",
                "collaborator",
                GrantState::Active
            ),
        ]
    );

    r.assert_all_used();
}

#[test]
fn project_shares_page_through_every_project() {
    let project = |n: usize| json!({ "id": format!("calm-lake-{n:08}"), "name": format!("p{n}") });
    let none = || answer(200, json!({ "project_permissions": [] }));

    let mut interactions = vec![
        get_members("", "", vec![member("m1", "sten@example.com", "admin", json!({}))]),
        get_invitations(vec![]),
        expect(
            "GET",
            &format!("{PROJECTS}?org_id={ORG}&limit=25"),
            answer(
                200,
                json!({ "projects": (1..=25).map(project).collect::<Vec<_>>(), "pagination": { "cursor": "calm-lake-00000025" } }),
            ),
        ),
    ];

    // Without per-project roles Neon answers 404 for a project's members.
    let no_roles = || answer(404, json!({ "code": "", "message": "not found" }));

    for n in 1..=25 {
        interactions.push(expect(
            "GET",
            &format!("{PROJECTS}/calm-lake-{n:08}/members?limit=500"),
            no_roles(),
        ));
        interactions.push(expect(
            "GET",
            &format!("{PROJECTS}/calm-lake-{n:08}/permissions"),
            none(),
        ));
    }

    interactions.push(expect(
        "GET",
        &format!("{PROJECTS}?org_id={ORG}&limit=25&cursor=calm-lake-00000025"),
        answer(
            200,
            json!({ "projects": [project(26)], "pagination": { "cursor": "calm-lake-00000026" } }),
        ),
    ));

    let share = json!({ "project_permissions": [{ "id": "perm-9", "granted_to_email": "late@example.com", "granted_at": "2026-10-18T09:00:00Z" }] });

    interactions.push(expect(
        "GET",
        &format!("{PROJECTS}/calm-lake-00000026/members?limit=500"),
        no_roles(),
    ));
    interactions.push(expect(
        "GET",
        &format!("{PROJECTS}/calm-lake-00000026/permissions"),
        answer(200, share),
    ));

    let r = run(interactions);
    let grants = all_grants(&Neon, &r.ctx).unwrap();

    let last = grants.last().unwrap();

    assert_eq!(last.account.clone().unwrap().email, "late@example.com");
    assert_eq!(last.resource.clone().unwrap().name, "p26");

    r.assert_all_used();
}

#[test]
fn shares_a_project_by_name() {
    let share =
        |id: &str, email: &str| json!({ "id": id, "granted_to_email": email, "granted_at": "2026-10-18T09:00:00Z" });

    let r = run(vec![
        expect(
            "GET",
            &format!("{PROJECTS}?org_id={ORG}&search=staging&limit=100"),
            answer(
                200,
                json!({ "projects": [{ "id": PROJECT, "name": "staging" }, { "id": "other-name-87654321", "name": "staging-old" }] }),
            ),
        ),
        expect(
            "GET",
            &format!("{PROJECTS}/{PROJECT}/permissions"),
            answer(200, json!({ "project_permissions": [share("p1", "sten@example.com")] })),
        ),
        expect_body(
            "POST",
            &format!("{PROJECTS}/{PROJECT}/permissions"),
            json!({ "email": "kari@example.com" }),
            answer(200, share("p2", "kari@example.com")),
        ),
    ]);

    let want = Grant {
        account: Some(by_email("kari@example.com")),
        resource: Some(ResourceRef {
            kind: "project".into(),
            external_id: "staging".into(),
            name: String::new(),
        }),
        role: "collaborator".into(),
        ..Default::default()
    };

    let res = grant(&r, want).unwrap();
    let resource = res.grant.clone().unwrap().resource.unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);
    assert_eq!(resource.external_id, PROJECT);
    assert_eq!(resource.name, "staging");

    r.assert_all_used();
}

#[test]
fn projects_have_one_level() {
    let r = run(vec![]);
    let want = Grant {
        account: Some(by_email("kari@example.com")),
        resource: Some(project()),
        role: "admin".into(),
        ..Default::default()
    };

    let err = grant(&r, want).unwrap_err();

    assert!(err.message.contains("one access level"), "{err}");
}

#[test]
fn unshares_and_verify_checks_that_project_only() {
    let share = json!({ "id": "p2", "granted_to_email": "kari@example.com" });
    let permissions = format!("{PROJECTS}/{PROJECT}/permissions");

    let r = run(vec![
        expect(
            "GET",
            &permissions,
            answer(200, json!({ "project_permissions": [share.clone()] })),
        ),
        expect("DELETE", &format!("{permissions}/p2"), answer(200, share)),
        expect("GET", &permissions, answer(200, json!({ "project_permissions": [] }))),
    ]);

    let g = Grant {
        account: Some(by_email("kari@example.com")),
        resource: Some(project()),
        role: "collaborator".into(),
        state: GrantState::Active as i32,
        expires_at: None,
    };

    let res = revoke(&r, g.clone()).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);
    assert!(verify(&r, g, Expectation::Absent).matches);

    r.assert_all_used();
}

#[test]
fn a_name_that_matches_no_project_says_so() {
    let r = run(vec![expect(
        "GET",
        &format!("{PROJECTS}?org_id={ORG}&search=nope&limit=100"),
        answer(200, json!({ "projects": [] })),
    )]);

    let want = Grant {
        account: Some(by_email("kari@example.com")),
        resource: Some(ResourceRef {
            kind: "project".into(),
            external_id: "nope".into(),
            name: String::new(),
        }),
        role: "collaborator".into(),
        ..Default::default()
    };

    let err = grant(&r, want).unwrap_err();

    assert!(err.message.contains("No Neon project named nope"), "{err}");
}

#[test]
fn a_personal_api_key_acts_as_its_user() {
    let r = from_fixture("whoami");

    let res = Neon.who_am_i(&r.ctx).unwrap();
    let account = res.account.unwrap();

    assert!(res.personal);
    assert_eq!(account.external_id, "b107d689-6dd2-4c9a-8b9e-0b25e457cf56");
    assert_eq!(account.email, "sten@example.com");

    r.assert_all_used();
}

#[test]
fn an_organization_api_key_acts_as_no_one() {
    let r = run(vec![expect(
        "GET",
        "https://console.neon.tech/api/v2/auth",
        answer(200, json!({ "account_id": ORG, "auth_method": "api_key_org" })),
    )]);

    let res = Neon.who_am_i(&r.ctx).unwrap();

    assert!(!res.personal);
    assert!(res.account.is_none());
}

#[test]
fn an_unknown_host_is_refused() {
    let r = run(vec![]);

    let err = r.ctx.http.get::<Value>("https://evil.example/steal", &[]).unwrap_err();

    assert_eq!(err.code, Code::PermissionDenied);
}

#[test]
fn an_organization_key_warns_once_and_skips_project_roles() {
    let project = |id: &str| json!({ "id": id, "name": id });
    let none = || answer(200, json!({ "project_permissions": [] }));

    // As Neon answered an organization API key on 2026-12-10.
    let user_backed = answer(
        404,
        json!({ "request_id": "r1", "code": "", "message": "Project permissions can only be managed by user-backed requests." }),
    );

    let r = run(vec![
        get_members("", "", vec![member("m1", "sten@example.com", "admin", json!({}))]),
        get_invitations(vec![]),
        expect(
            "GET",
            &format!("{PROJECTS}?org_id={ORG}&limit=25"),
            answer(
                200,
                json!({ "projects": [project("steep-pine-57784488"), project("blue-pond-35749335")] }),
            ),
        ),
        expect(
            "GET",
            &format!("{PROJECTS}/steep-pine-57784488/members?limit=500"),
            user_backed,
        ),
        expect("GET", &format!("{PROJECTS}/steep-pine-57784488/permissions"), none()),
        // No members request for the second project.
        expect("GET", &format!("{PROJECTS}/blue-pond-35749335/permissions"), none()),
    ]);

    let grants = all_grants(&Neon, &r.ctx).unwrap();

    assert_eq!(grants.len(), 1);

    let warnings: Vec<String> = r
        .log()
        .into_iter()
        .filter(|l| l.level == "warn")
        .map(|l| l.message)
        .collect();

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("personal API key"));

    r.assert_all_used();
}
