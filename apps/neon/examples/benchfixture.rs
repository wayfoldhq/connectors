//! Writes a fixture with 10,000 Neon members in 100 pages and 20
//! invitations, for `wayfold connector bench`.
//!
//! cargo run -p neon --example benchfixture -- <out.json>

use serde_json::{Value, json};

const ORG: &str = "org-morning-bread-81040908";
const PAGES: usize = 100;
const PAGE_SIZE: usize = 100;

fn main() {
    let Some(out) = std::env::args().nth(1) else {
        eprintln!("usage: benchfixture <out.json>");
        std::process::exit(2);
    };

    let base = format!("https://console.neon.tech/api/v2/organizations/{ORG}");

    let invitations: Vec<Value> = (0..20)
        .map(|i| json!({ "id": format!("inv-{i}"), "email": format!("invited{i}@example.com"), "org_id": ORG, "role": "viewer" }))
        .collect();

    let mut interactions = vec![answer(
        &format!("{base}/invitations"),
        json!({ "invitations": invitations }),
    )];

    for page in 0..PAGES {
        let mut url = format!("{base}/members?limit=100");

        if page > 0 {
            url.push_str(&format!("&cursor=c{page}"));
        }

        let members: Vec<Value> = (0..PAGE_SIZE)
            .map(|i| {
                let n = page * PAGE_SIZE + i;

                json!({
                    "member": { "id": format!("m-{n}"), "user_id": format!("u-{n}"), "org_id": ORG, "role": "editor" },
                    "user": { "email": format!("person{n}@example.com") },
                })
            })
            .collect();

        let pagination = if page < PAGES - 1 {
            json!({ "next": format!("c{}", page + 1) })
        } else {
            json!({})
        };

        interactions.push(answer(&url, json!({ "members": members, "pagination": pagination })));
    }

    let fixture = json!({
        "source": "synthetic bench: 10,000 members in 100 pages, 20 invitations",
        "interactions": interactions,
    });

    if let Err(err) = std::fs::write(&out, fixture.to_string()) {
        eprintln!("{out}: {err}");
        std::process::exit(1);
    }
}

fn answer(url: &str, body: Value) -> Value {
    json!({
        "request": { "method": "GET", "url": url },
        "response": { "status": 200, "headers": { "content-type": "application/json" }, "body": body },
    })
}
