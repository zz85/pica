//! The desktop app's sign-in.
//!
//! It's a refresh token in the Keychain. The app's own item is only read. macOS
//! asks the user each time a program does that, so Pica keeps a copy with its other
//! sign-ins.

use crate::{
    Stop,
    http::{self, Body, Headers, retry_delay},
    session::{Attempt, Grant, Secret, SignIn},
};
use std::{io, time::Duration};
use zeroize::Zeroizing;

/// The refresh token was issued to this name, so the exchange must repeat it.
const APP_NAME: &str = "com.amazon.clouddrive.mac";
const SIGN_IN: &str = "https://api.amazon.com/auth/token";

/// Reads the refresh token. The argument is true if Amazon has just refused the
/// one from before.
pub type ReadToken = Box<dyn Fn(bool) -> io::Result<Secret> + Send + Sync>;

pub struct AppSignIn(pub ReadToken);

impl SignIn for AppSignIn {
    fn read(&self, refused: bool) -> io::Result<Secret> {
        (self.0)(refused)
    }

    fn exchange(&self, secret: &str, stop: &Stop) -> Attempt {
        request(secret, stop)
    }

    fn refused(&self, code: Option<&str>) -> String {
        let code = code.map_or(String::new(), |code| format!(" ({code})"));
        format!(
            "Amazon no longer accepts the sign-in{code}. \
             Sign in to the Amazon Photos app again, then connect"
        )
    }

    fn unavailable(&self, why: &str) -> String {
        format!("Can't reach Amazon's sign-in: {why}")
    }
}

/// Redirects are not followed, so the secret can't go anywhere else.
fn request(refresh: &str, stop: &Stop) -> Attempt {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("app_name", APP_NAME)
        .append_pair("source_token", refresh)
        .append_pair("source_token_type", "refresh_token")
        .append_pair("requested_token_type", "access_token")
        .finish();
    let form = Zeroizing::new(form);
    let mut headers = Headers::default();
    if let Err(e) = headers.add("accept", "application/json") {
        return Attempt::broke(e);
    }
    let post = reqwest::Method::POST;
    let answer = match http::send(post, SIGN_IN, headers, Body::Form(&form), stop) {
        Ok(answer) => answer,
        Err(e) => return Attempt::broke(e),
    };
    let status = answer.status();
    let wait = retry_delay(answer.header("retry-after"));
    let body = match answer.body() {
        Ok(body) => Zeroizing::new(body),
        Err(e) => return Attempt::broke(e),
    };
    match status {
        200 => match parse_grant(&body) {
            Some(grant) => Attempt::Granted(grant),
            None => Attempt::Failed("unexpected answer".into()),
        },
        400 | 401 => Attempt::Refused(error_code(&body)),
        408 | 429 | 500..=599 => Attempt::Retry(format!("HTTP {status}"), wait),
        status => Attempt::Failed(format!("HTTP {status}")),
    }
}

fn parse_grant(body: &[u8]) -> Option<Grant> {
    #[derive(serde::Deserialize)]
    struct Body {
        access_token: String,
        expires_in: Option<serde_json::Value>,
    }
    let body: Body = serde_json::from_slice(body).ok()?;
    let expires_in = body
        .expires_in
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(3600)
        .min(86_400);
    Grant::new(body.access_token, Duration::from_secs(expires_in))
}

/// Only a short identifier is kept, because an error can repeat the request.
fn error_code(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    ["/error", "/error/code", "/response/error/code"]
        .iter()
        .find_map(|p| crate::session::code(v.pointer(p)?.as_str()?))
}

/// The app's refresh token. The argument is true if Amazon has just refused
/// the one from before, so that the copy must be out of date.
#[cfg(target_os = "macos")]
pub fn from_keychain(refused: bool) -> io::Result<Secret> {
    use crate::keychain::{self, OURS};
    const COPY: &str = "Amazon Photos";
    let _reading = keychain::one_at_a_time();
    if refused {
        OURS.forget(COPY)?;
    } else if let Some(token) = OURS.read(COPY)? {
        // Signing out of the app ends this too.
        if keychain::find(APP_NAME, APP_ITEM)?.is_some() {
            return Ok(token);
        }
        OURS.forget(COPY)?;
    }
    let token = original()?;
    // Without a copy, macOS only asks again next time.
    let _ = OURS.save(COPY, &token);
    Ok(token)
}

#[cfg(target_os = "macos")]
const APP_ITEM: &str = "amzp-rt";

#[cfg(target_os = "macos")]
fn original() -> io::Result<Secret> {
    use crate::{keychain::Failed, session::SignInError};
    let missing = || SignInError(NOT_SIGNED_IN.into());
    let bytes = security_framework::passwords::get_generic_password(APP_NAME, APP_ITEM)
        .map(Zeroizing::new)
        .map_err(|error| match Failed::from(error) {
            Failed::Missing => missing().into(),
            Failed::Refused => SignInError(
                "Pica needs the Amazon Photos app's sign-in. Connect again and choose Allow".into(),
            )
            .into(),
            failed => io::Error::from(failed),
        })?;
    let token = std::str::from_utf8(&bytes).unwrap_or_default().trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(missing().into());
    }
    Ok(Zeroizing::new(token.to_owned()))
}

pub const NOT_SIGNED_IN: &str = "Sign in to the Amazon Photos app, then connect again";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_never_repeat_free_text_from_the_response() {
        let code = |body: &str| error_code(body.as_bytes());
        assert_eq!(
            code(r#"{"error":"invalid_grant","error_description":"token Atnr|x"}"#).unwrap(),
            "invalid_grant"
        );
        assert_eq!(
            code(r#"{"response":{"error":{"code":"InvalidToken","message":"m"}}}"#).unwrap(),
            "InvalidToken"
        );
        for body in ["Atnr|secret", r#"{"error":"bad token Atnr|secret"}"#, "{}"] {
            assert_eq!(code(body), None);
        }
    }

    #[test]
    fn grants_need_a_token_that_fits_a_header() {
        let life = |body: &str| Some(parse_grant(body.as_bytes())?.life.as_secs());
        let body = r#"{"access_token":"Atna|a","expires_in":"1800"}"#;
        assert_eq!(life(body), Some(1800));
        assert_eq!(life(r#"{"access_token":"a"}"#), Some(3600));
        for body in [
            r#"{"access_token":"a\r\nx: y"}"#,
            r#"{"access_token":""}"#,
            "[]",
        ] {
            assert_eq!(life(body), None);
        }
    }
}
