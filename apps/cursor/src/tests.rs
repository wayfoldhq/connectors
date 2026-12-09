use serde_json::{Value, json};
use wayfold_connector::replay::{Interaction, Response};
use wayfold_connector::testing::{Run, expect, expect_body, json as answer};
use wayfold_connector::{
    AccountRef, Code, Connector, Error, Grant, GrantState, Outcome, ResourceRef, RevokeRequest, RevokeResponse,
    all_accounts, all_grants,
};

use crate::Cursor;

const B: &str = "https://api.cursor.com";

const HOSTS: &[&str] = &["api.cursor.com"];

fn run(interactions: Vec<Interaction>) -> Run {
    Run::new(HOSTS, &[], interactions)
}

fn remove(body: Value, response: Response) -> Interaction {
    expect_body("POST", &format!("{B}/teams/remove-member"), body, response)
}

fn grant(account: AccountRef) -> Grant {
    Grant {
        account: Some(account),
        resource: Some(ResourceRef {
            kind: "team".into(),
            external_id: "cursor".into(),
            name: String::new(),
        }),
        role: "member".into(),
        state: GrantState::Active as i32,
        expires_at: None,
    }
}

fn by_email(email: &str) -> AccountRef {
    AccountRef {
        email: email.into(),
        ..Default::default()
    }
}

fn revoke(r: &Run, g: Grant) -> Result<RevokeResponse, Error> {
    Cursor.revoke(
        &r.ctx,
        &RevokeRequest {
            grant: Some(g),
            ..Default::default()
        },
    )
}

fn team_members() -> Interaction {
    expect(
        "GET",
        &format!("{B}/teams/members"),
        answer(
            200,
            json!({
                "teamMembers": [
                    { "id": "user_PDSPmvukpYgZEDXsoNirw3CFhy", "name": "Alex", "email": "developer@company.com", "role": "member", "isRemoved": false },
                    { "id": "user_2", "name": "Sam", "email": "Admin@Company.com", "role": "owner", "isRemoved": false },
                    { "id": "user_3", "name": "Gone", "email": "gone@company.com", "role": "member", "isRemoved": true },
                ],
            }),
        ),
    )
}

#[test]
fn the_admin_key_is_sent_as_the_http_basic_username() {
    let manifest = include_str!("../manifest.yaml");

    assert!(manifest.contains("header: Authorization"), "{manifest}");
    assert!(manifest.contains("prefix: \"Basic \""), "{manifest}");
    assert!(manifest.contains("format: basic"), "{manifest}");
}

#[test]
fn lists_members_leaving_out_removed_ones() {
    let r = run(vec![team_members()]);

    let grants = all_grants(&Cursor, &r.ctx).unwrap();
    let got: Vec<String> = grants
        .iter()
        .map(|g| format!("{}:{}", g.account.clone().unwrap().email, g.role))
        .collect();

    assert_eq!(got, vec!["developer@company.com:member", "admin@company.com:owner"]);

    r.assert_all_used();
}

#[test]
fn lists_accounts_with_their_names() {
    let r = run(vec![team_members()]);

    let accounts = all_accounts(&Cursor, &r.ctx).unwrap();
    let got: Vec<(String, String)> = accounts
        .iter()
        .map(|a| (a.email.clone(), a.display_name.clone()))
        .collect();

    assert_eq!(
        got,
        vec![
            ("developer@company.com".into(), "Alex".into()),
            ("admin@company.com".into(), "Sam".into())
        ]
    );

    r.assert_all_used();
}

#[test]
fn removes_by_user_id_when_known_else_by_email() {
    let by_id = run(vec![remove(
        json!({ "userId": "user_1" }),
        answer(
            200,
            json!({ "success": true, "userId": "user_1", "hasBillingCycleUsage": true }),
        ),
    )]);

    let account = AccountRef {
        external_id: "user_1".into(),
        email: "x@company.com".into(),
        handle: String::new(),
    };
    let res = revoke(&by_id, grant(account)).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);
    assert_eq!(by_id.log()[0].fields[0].name, "userId");

    by_id.assert_all_used();

    let by_mail = run(vec![remove(
        json!({ "email": "x@company.com" }),
        answer(
            200,
            json!({ "success": true, "userId": "user_1", "hasBillingCycleUsage": false }),
        ),
    )]);

    let res = revoke(&by_mail, grant(by_email("x@company.com"))).unwrap();

    assert_eq!(res.outcome(), Outcome::Applied);

    by_mail.assert_all_used();
}

#[test]
fn someone_who_isnt_a_member_is_a_no_op() {
    let r = run(vec![remove(
        json!({ "email": "x@company.com" }),
        answer(400, json!({ "error": "User is not a member of this team" })),
    )]);

    let res = revoke(&r, grant(by_email("x@company.com"))).unwrap();

    assert_eq!(res.outcome(), Outcome::NoChange);
}

#[test]
fn non_enterprise_teams_get_a_hint_to_remove_in_the_dashboard() {
    let r = run(vec![remove(
        json!({ "email": "x@company.com" }),
        answer(403, json!({ "error": "Forbidden", "message": "Enterprise only" })),
    )]);

    let err = revoke(&r, grant(by_email("x@company.com"))).unwrap_err();

    assert_eq!(err.code, Code::PermissionDenied);
    assert!(err.hint.unwrap_or_default().contains("Enterprise"));
}

#[test]
fn other_resources_and_unknown_people_are_refused() {
    let r = run(vec![]);
    let mut other = grant(by_email("x@company.com"));

    other.resource = Some(ResourceRef {
        kind: "project".into(),
        ..Default::default()
    });

    assert_eq!(revoke(&r, other).unwrap_err().code, Code::InvalidRequest);
    assert_eq!(
        revoke(&r, grant(AccountRef::default())).unwrap_err().code,
        Code::InvalidRequest
    );
}
