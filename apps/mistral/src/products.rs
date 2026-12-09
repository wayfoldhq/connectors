//! Seats: a product's subscription type in a member's `subscription_types`.

use serde_json::json;
use wayfold_connector::{
    Code, Ctx, Error, Grant, GrantResponse, GrantState, Outcome, ResourceRef, Result, RevokeResponse,
};

use crate::{PRODUCTS, User, find_user, product_resource, user_url};

/// Mistral's subscription type for a product, after checking the role.
fn product_type(resource: &ResourceRef, role: &str) -> Result<&'static str> {
    let Some((_, kind)) = PRODUCTS.iter().find(|(id, _)| *id == resource.external_id) else {
        let message = format!(
            "Unknown Mistral product \"{}\" (chat, mistral_code)",
            resource.external_id
        );

        return Err(Error::new(Code::InvalidRequest, message));
    };

    if role != "user" {
        return Err(Error::new(
            Code::InvalidRequest,
            format!("The product role is \"user\", not \"{role}\""),
        ));
    }

    Ok(kind)
}

fn set_seats(ctx: &Ctx, user: &User, seats: &[String]) -> Result<()> {
    let _: User = ctx
        .http
        .patch(&user_url(&user.uuid), &json!({ "subscription_types": seats }))?;

    Ok(())
}

pub(crate) fn grant(ctx: &Ctx, want: &Grant) -> Result<GrantResponse> {
    let resource = want.resource.clone().unwrap_or_default();
    let kind = product_type(&resource, &want.role)?;
    let account = want.account.clone().unwrap_or_default();

    let Some(user) = find_user(ctx, &account)? else {
        let who = if account.email.is_empty() {
            "This person"
        } else {
            &account.email
        };

        return Err(
            Error::new(Code::NotFound, format!("{who} isn't a Mistral member yet")).with_hint(
                "Give them organization access first; seats can be assigned once they've accepted the invitation.",
            ),
        );
    };

    let grant = Grant {
        account: Some(user.account()),
        resource: Some(product_resource(&resource.external_id)),
        role: "user".into(),
        state: GrantState::Active as i32,
        expires_at: None,
    };

    if user.has_seat(kind) {
        return Ok(GrantResponse {
            outcome: Outcome::NoChange as i32,
            grant: Some(grant),
        });
    }

    let mut seats = user.seats();

    seats.push(kind.to_string());
    set_seats(ctx, &user, &seats)?;
    ctx.log
        .info("assigned seat", &[("user_uuid", &user.uuid), ("product", kind)]);

    Ok(GrantResponse {
        outcome: Outcome::Applied as i32,
        grant: Some(grant),
    })
}

pub(crate) fn revoke(ctx: &Ctx, grant: &Grant) -> Result<RevokeResponse> {
    let resource = grant.resource.clone().unwrap_or_default();
    let kind = product_type(&resource, &grant.role)?;
    let account = grant.account.clone().unwrap_or_default();

    let Some(user) = find_user(ctx, &account)? else {
        return Ok(RevokeResponse {
            outcome: Outcome::NoChange as i32,
        });
    };

    if !user.has_seat(kind) {
        return Ok(RevokeResponse {
            outcome: Outcome::NoChange as i32,
        });
    }

    let seats: Vec<String> = user.seats().into_iter().filter(|t| t != kind).collect();

    set_seats(ctx, &user, &seats)?;
    ctx.log
        .info("removed seat", &[("user_uuid", &user.uuid), ("product", kind)]);

    Ok(RevokeResponse {
        outcome: Outcome::Applied as i32,
    })
}
