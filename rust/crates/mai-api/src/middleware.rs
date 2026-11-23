use std::collections::HashMap;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::auth::AuthProfile;
use crate::security::{is_mutating_or_sensitive, ApiError, PathRedactor};
use crate::state::AppState;

pub async fn browser_boundary_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let headers = req.headers();
    let method = req.method().clone();
    let path = req.uri().path().to_string();

    let validated_host = state.boundary.validate_host(headers)?;
    let origin_opt = if is_mutating_or_sensitive(&method, &path) || method == Method::OPTIONS {
        state.boundary.validate_origin(headers, &validated_host)?
    } else {
        None
    };

    if method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        state
            .boundary
            .apply_cors_headers(resp.headers_mut(), origin_opt.as_deref());
        return Ok(resp);
    }

    if path.starts_with("/static") || path.starts_with("/app") {
        let (mut parts, body) = req.into_parts();
        RequireAdminAuth::from_request_parts(&mut parts, &state).await?;
        let req = Request::from_parts(parts, body);
        let mut resp = next.run(req).await;
        resp.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            axum::http::HeaderValue::from_static("nosniff"),
        );
        resp.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            axum::http::HeaderValue::from_static(
                "default-src 'self'; object-src 'none'; frame-ancestors 'none'",
            ),
        );
        return Ok(resp);
    }
    let mut resp = next.run(req).await;
    state
        .boundary
        .apply_cors_headers(resp.headers_mut(), origin_opt.as_deref());
    Ok(resp)
}

pub struct RequireAdminAuth;

impl FromRequestParts<AppState> for RequireAdminAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth_hdr = parts
            .headers
            .get(header::AUTHORIZATION)
            .map(|v| v.to_str().map_err(|_| ApiError::unauthorized()))
            .transpose()?;

        match state.auth.profile {
            AuthProfile::LoopbackDefault => {
                // If an Authorization header is sent, it MUST be valid admin Bearer (never Basic/OPDS)
                if let Some(hdr) = auth_hdr {
                    if !state.auth.verify_bearer(hdr) {
                        return Err(ApiError::unauthorized());
                    }
                }
                Ok(RequireAdminAuth)
            }
            AuthProfile::LoopbackManaged | AuthProfile::Network => {
                let Some(hdr) = auth_hdr else {
                    return Err(ApiError::unauthorized());
                };
                if !state.auth.verify_bearer(hdr) {
                    return Err(ApiError::unauthorized());
                }
                Ok(RequireAdminAuth)
            }
        }
    }
}

fn require_opds(parts: &Parts, state: &AppState, public_catalog: bool) -> Result<(), ApiError> {
    let Some(value) = parts.headers.get(header::AUTHORIZATION) else {
        return if public_catalog && state.auth.profile == AuthProfile::LoopbackDefault {
            Ok(())
        } else {
            Err(ApiError::unauthorized_basic())
        };
    };
    let hdr = value.to_str().map_err(|_| ApiError::unauthorized_basic())?;
    if state.auth.verify_bearer(hdr) {
        return Ok(());
    }
    if state.auth.rate_limited("opds") {
        return Err(ApiError::unauthorized_basic());
    }
    if state.auth.verify_opds_basic(hdr) {
        state.auth.clear_failures("opds");
        return Ok(());
    }
    state.auth.record_failure("opds");
    Err(ApiError::unauthorized_basic())
}

pub struct RequireOpdsFileAuth;
impl FromRequestParts<AppState> for RequireOpdsFileAuth {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        require_opds(parts, state, false)?;
        Ok(Self)
    }
}

pub struct RequireOpdsCatalogAuth;
impl FromRequestParts<AppState> for RequireOpdsCatalogAuth {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        require_opds(parts, state, true)?;
        Ok(Self)
    }
}

pub fn redactor_from_parts(parts: &Parts, state: &AppState) -> PathRedactor {
    let query_redact = parts.uri.query().and_then(|q| {
        let map: HashMap<String, String> = q
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        map.get("redact_paths").and_then(|v| match v.as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        })
    });
    // Effective authentication of THIS request (valid admin Bearer), not mere reachability.
    let authenticated = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|hdr| state.auth.verify_bearer(hdr));
    // `MAI_EXPOSE_FULL_PATHS` only applies to the managed private bridge (explicit insecure
    // private-network exception), never behind an external TLS proxy (O2).
    let exposure_allowed = state.cfg.expose_full_paths
        && state.cfg.allow_insecure_private_network_http
        && !state.cfg.behind_tls_proxy;
    PathRedactor::resolve(
        state.auth.is_network_profile,
        exposure_allowed,
        authenticated,
        query_redact,
    )
}

pub struct Redactor(pub PathRedactor);

impl FromRequestParts<AppState> for Redactor {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Redactor(redactor_from_parts(parts, state)))
    }
}
