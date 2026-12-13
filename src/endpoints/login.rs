use actix_web::{get, post, web, HttpResponse};
use askama::Template;
use serde::Deserialize;

use crate::args::{Args, ARGS};
use crate::util::auth::{
    auth_enabled, build_session_cookie, clear_session_cookie, verify_credentials,
};

#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate<'a> {
    args: &'a Args,
    error: String,
    next: String,
}

#[derive(Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
}

#[derive(Deserialize)]
pub struct LoginForm {
    username: String,
    password: String,
    next: Option<String>,
}

fn safe_next_path(raw: Option<&str>) -> String {
    match raw {
        Some(p) if p.starts_with('/') && !p.starts_with("//") => p.to_string(),
        _ => format!("{}/", ARGS.public_path_as_str()),
    }
}

#[get("/login")]
pub async fn get_login(query: web::Query<LoginQuery>) -> HttpResponse {
    if !auth_enabled() {
        return HttpResponse::Found()
            .append_header(("Location", format!("{}/", ARGS.public_path_as_str())))
            .finish();
    }

    let next = safe_next_path(query.next.as_deref());
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(
        LoginTemplate {
            args: &ARGS,
            error: String::new(),
            next,
        }
        .render()
        .unwrap_or_else(|_| String::from("Login")),
    )
}

#[post("/login")]
pub async fn post_login(form: web::Form<LoginForm>) -> HttpResponse {
    let next = safe_next_path(form.next.as_deref());

    if verify_credentials(&form.username, &form.password) {
        HttpResponse::SeeOther()
            .cookie(build_session_cookie(&form.username))
            .append_header(("Location", next))
            .finish()
    } else {
        HttpResponse::Unauthorized()
            .content_type("text/html; charset=utf-8")
            .body(
                LoginTemplate {
                    args: &ARGS,
                    error: String::from("Invalid username or password."),
                    next,
                }
                .render()
                .unwrap_or_else(|_| String::from("Invalid username or password.")),
            )
    }
}

#[get("/logout")]
pub async fn get_logout() -> HttpResponse {
    HttpResponse::SeeOther()
        .cookie(clear_session_cookie())
        .append_header(("Location", format!("{}/login", ARGS.public_path_as_str())))
        .finish()
}

#[post("/logout")]
pub async fn post_logout() -> HttpResponse {
    HttpResponse::SeeOther()
        .cookie(clear_session_cookie())
        .append_header(("Location", format!("{}/login", ARGS.public_path_as_str())))
        .finish()
}
