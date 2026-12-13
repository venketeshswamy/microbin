use actix_multipart::Multipart;
use actix_web::body::EitherBody;
use actix_web::cookie::{Cookie, SameSite};
use actix_web::dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform};
use actix_web::http::header::{self, HeaderValue};
use actix_web::web::Bytes;
use actix_web::{Error, HttpResponse};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use futures::future::{ok, LocalBoxFuture, Ready};
use futures::TryStreamExt;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::args::ARGS;

type HmacSha256 = Hmac<Sha256>;

pub const SESSION_COOKIE_NAME: &str = "notes_session";
pub const SESSION_TTL_SECS: i64 = 60 * 60 * 24 * 30; // 30 days

/// Constant-time byte slice equality check.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u8;
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ab = *a.get(i).unwrap_or(&0);
        let bb = *b.get(i).unwrap_or(&0);
        diff |= ab ^ bb;
    }
    diff == 0
}

pub fn auth_enabled() -> bool {
    ARGS.auth_basic_username
        .as_ref()
        .map(|u| !u.trim().is_empty())
        .unwrap_or(false)
        && ARGS
            .auth_basic_password
            .as_ref()
            .map(|p| !p.is_empty())
            .unwrap_or(false)
}

pub fn verify_credentials(username: &str, password: &str) -> bool {
    match (
        ARGS.auth_basic_username.as_ref(),
        ARGS.auth_basic_password.as_ref(),
    ) {
        (Some(conf_user), Some(conf_pwd)) => {
            let user_ok = constant_time_eq(username.as_bytes(), conf_user.as_bytes());
            let pwd_ok = constant_time_eq(password.as_bytes(), conf_pwd.as_bytes());
            user_ok & pwd_ok
        }
        _ => false,
    }
}

fn session_signing_key() -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"notes-session-key-v1:");
    if let Some(secret) = ARGS.session_secret.as_ref() {
        hasher.update(secret.as_bytes());
        hasher.update(b":");
    }
    if let Some(u) = ARGS.auth_basic_username.as_ref() {
        hasher.update(u.as_bytes());
        hasher.update(b":");
    }
    if let Some(p) = ARGS.auth_basic_password.as_ref() {
        hasher.update(p.as_bytes());
    }
    hasher.finalize().into()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn create_session_token(username: &str) -> String {
    let exp = now_secs() + SESSION_TTL_SECS;
    let payload = format!("{}:{}", exp, username);
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload.as_bytes());

    let key = session_signing_key();
    let mut mac = HmacSha256::new_from_slice(&key).expect("HMAC accepts any key size");
    mac.update(payload_b64.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());

    format!("{}.{}", payload_b64, sig_b64)
}

pub fn verify_session_token(token: &str) -> bool {
    let mut parts = token.splitn(2, '.');
    let (Some(payload_b64), Some(sig_b64)) = (parts.next(), parts.next()) else {
        return false;
    };

    let key = session_signing_key();
    let mut mac = HmacSha256::new_from_slice(&key).expect("HMAC accepts any key size");
    mac.update(payload_b64.as_bytes());
    let expected_sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());

    if !constant_time_eq(sig_b64.as_bytes(), expected_sig.as_bytes()) {
        return false;
    }

    let Ok(payload_bytes) = URL_SAFE_NO_PAD.decode(payload_b64.as_bytes()) else {
        return false;
    };
    let Ok(payload) = String::from_utf8(payload_bytes) else {
        return false;
    };

    let mut fields = payload.splitn(2, ':');
    let (Some(exp_str), Some(username)) = (fields.next(), fields.next()) else {
        return false;
    };
    let Ok(exp) = exp_str.parse::<i64>() else {
        return false;
    };
    if exp < now_secs() {
        return false;
    }

    match ARGS.auth_basic_username.as_ref() {
        Some(conf_user) => constant_time_eq(username.as_bytes(), conf_user.as_bytes()),
        None => false,
    }
}

pub fn build_session_cookie(username: &str) -> Cookie<'static> {
    Cookie::build(SESSION_COOKIE_NAME, create_session_token(username))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(actix_web::cookie::time::Duration::seconds(SESSION_TTL_SECS))
        .finish()
}

pub fn clear_session_cookie() -> Cookie<'static> {
    Cookie::build(SESSION_COOKIE_NAME, "")
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(actix_web::cookie::time::Duration::seconds(0))
        .finish()
}

fn check_basic_auth_header(req: &ServiceRequest) -> bool {
    let Some(header_val) = req.headers().get(header::AUTHORIZATION) else {
        return false;
    };
    let Ok(auth_str) = header_val.to_str() else {
        return false;
    };
    let Some(encoded) = auth_str.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return false;
    };
    let Ok(creds) = String::from_utf8(decoded) else {
        return false;
    };
    let Some((user, pass)) = creds.split_once(':') else {
        return false;
    };
    verify_credentials(user, pass)
}

pub fn is_request_authenticated(req: &ServiceRequest) -> bool {
    if !auth_enabled() {
        return true;
    }

    if let Some(cookie) = req.cookie(SESSION_COOKIE_NAME) {
        if verify_session_token(cookie.value()) {
            return true;
        }
    }

    check_basic_auth_header(req)
}

fn wants_html(req: &ServiceRequest) -> bool {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("text/html"))
        .unwrap_or(false)
}

/// Middleware supporting both signed session cookies (web login form)
/// and HTTP Basic Auth headers (for curl/scripts).
pub struct AuthMiddleware;

impl<S, B> Transform<S, ServiceRequest> for AuthMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type InitError = ();
    type Transform = AuthMiddlewareService<S>;
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ok(AuthMiddlewareService { service })
    }
}

pub struct AuthMiddlewareService<S> {
    service: S,
}

impl<S, B> Service<ServiceRequest> for AuthMiddlewareService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error>,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        if is_request_authenticated(&req) {
            let fut = self.service.call(req);
            return Box::pin(async move {
                let res = fut.await?;
                Ok(res.map_into_left_body())
            });
        }

        if wants_html(&req) {
            let next = req.uri().path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
            let encoded_next =
                percent_encoding::utf8_percent_encode(next, percent_encoding::NON_ALPHANUMERIC)
                    .to_string();
            let location = format!("{}/login?next={}", ARGS.public_path_as_str(), encoded_next);
            let res = HttpResponse::SeeOther()
                .append_header((header::LOCATION, location))
                .finish()
                .map_into_right_body();
            return Box::pin(async move { Ok(req.into_response(res)) });
        }

        let res = HttpResponse::Unauthorized()
            .append_header((
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"Personal Notes\""),
            ))
            .body("Authentication required.")
            .map_into_right_body();
        Box::pin(async move { Ok(req.into_response(res)) })
    }
}

pub async fn password_from_multipart(mut payload: Multipart) -> Result<String, Error> {
    let mut password = String::new();

    while let Some(mut field) = payload.try_next().await? {
        if field.name() == Some("password") {
            let password_bytes = field.bytes(1024).await.unwrap_or_else(|_| Ok(Bytes::new()))?;
            password = String::from_utf8_lossy(&password_bytes).to_string();
        }
    }
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_constant_time_eq() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreu"));
        assert!(!constant_time_eq(b"secret", b"secret1"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn test_tampered_session_token_rejected() {
        let token = create_session_token("admin");
        let tampered = format!("{}x", token);
        assert!(!verify_session_token(&tampered));
        assert!(!verify_session_token("not-a-valid-token"));
    }
}
