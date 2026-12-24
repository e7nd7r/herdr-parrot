//! The two discovery documents. Every URL comes from the configured public URL,
//! because the caller controls `Host`.

use axum::{Json, extract::State};
use serde_json::{Value, json};

use super::OAuth;

pub(super) const RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource/mcp";
pub(super) const RESOURCE_ROOT_PATH: &str = "/.well-known/oauth-protected-resource";
pub(super) const SERVER_PATH: &str = "/.well-known/oauth-authorization-server";

pub(super) async fn protected_resource(State(oauth): State<OAuth>) -> Json<Value> {
    let identity = &oauth.0.identity;
    Json(json!({
        "resource": identity.resource,
        "authorization_servers": [identity.issuer],
        "bearer_methods_supported": ["header"],
    }))
}

pub(super) async fn authorization_server(State(oauth): State<OAuth>) -> Json<Value> {
    let issuer = &oauth.0.identity.issuer;
    // Claude uses its metadata document as `client_id` only when both the
    // document support and the `none` method are advertised.
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    }))
}
