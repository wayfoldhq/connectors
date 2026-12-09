//! Sending a GraphQL query to Linear and reading its errors.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use wayfold_connector::{Code, Ctx, Error, Result};

pub(crate) const ENDPOINT: &str = "https://api.linear.app/graphql";

const KEY_HINT: &str =
    "Use a personal API key from Linear → Settings → Account → Security & access → Personal API keys.";

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,

    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,

    #[serde(default)]
    extensions: Extensions,
}

#[derive(Default, Deserialize)]
struct Extensions {
    #[serde(default)]
    code: String,
}

/// Runs a query and returns its data. Linear reports errors in the answer's
/// `errors`, with HTTP 200 or an error status; either way the first error's
/// code decides what kind of failure it is.
pub(crate) fn query<T: DeserializeOwned>(ctx: &Ctx, query: &str, variables: Value) -> Result<T> {
    let body = json!({ "query": query, "variables": variables });

    let answer: Answer<T> = match ctx.http.post(ENDPOINT, &body) {
        Ok(answer) => answer,
        Err(err) => return Err(from_http_error(err)),
    };

    if let Some(first) = answer.errors.first() {
        return Err(classify(&first.extensions.code, &first.message, None));
    }

    answer
        .data
        .ok_or_else(|| Error::new(Code::Upstream, "Linear answered without data or errors"))
}

/// An error status: use the GraphQL error inside it when there is one.
fn from_http_error(err: Error) -> Error {
    let first = err
        .body
        .as_ref()
        .and_then(|b| b.get("errors"))
        .and_then(|e| e.get(0))
        .cloned();

    let Some(first) = first else {
        return with_key_hint(err);
    };

    let code = first
        .pointer("/extensions/code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = first.get("message").and_then(Value::as_str).unwrap_or(&err.message);

    classify(code, message, err.status)
}

fn classify(code: &str, message: &str, status: Option<u16>) -> Error {
    let kind = match code {
        "AUTHENTICATION_ERROR" => Code::Unauthenticated,
        "FORBIDDEN" => Code::PermissionDenied,
        "RATELIMITED" => Code::RateLimited,
        "INPUT_ERROR" | "GRAPHQL_VALIDATION_FAILED" | "BAD_USER_INPUT" => Code::InvalidRequest,
        _ => match status {
            Some(status) => Code::for_status(status),
            None => Code::Upstream,
        },
    };

    let mut err = Error::new(kind, format!("Linear: {message}"));
    err.status = status;

    with_key_hint(err)
}

fn with_key_hint(err: Error) -> Error {
    if matches!(err.code, Code::Unauthenticated) {
        return err.with_hint(KEY_HINT);
    }

    err
}
