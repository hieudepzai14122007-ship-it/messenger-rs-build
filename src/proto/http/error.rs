// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/http.go:397-483 and
// pkg/messagix/types/error.go), AGPL-3.0-or-later.

/// Typed HTTP errors (MX `httpclient.Err*`). Returned inside `anyhow::Error` by the public
/// functions; use [`is_session_expired`] to detect the "log in again" case.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    /// MX `ErrTokenInvalidated` (and `ErrUserIDIsZero`, `ErrTokenInvalidatedRedirect`): the
    /// cookies are not (or no longer) logged in.
    #[error("session expired or not logged in, log in again ({0})")]
    TokenInvalidated(String),
    /// MX `ErrChallengeRequired`.
    #[error(
        "Facebook asks for a security check: open the website or app, complete it, then log in again"
    )]
    ChallengeRequired { url: String },
    /// MX `ErrCheckpointRequired`.
    #[error("Facebook put the account on a checkpoint: open the website or app, then log in again")]
    CheckpointRequired { url: String },
    /// MX `ErrConsentRequired`.
    #[error("Facebook asks for consent to new terms: open the website or app, then log in again")]
    ConsentRequired { url: String },
    /// MX `ErrAccountSuspended`.
    #[error("the account is suspended")]
    AccountSuspended { url: String },
    /// MX `ErrRateLimited` (HTTP 429).
    #[error("Meta is rate-limiting requests from this network (HTTP 429), wait a few minutes")]
    RateLimited,
    /// MX `ErrUnexpectedError`: HTTP status >= 400.
    #[error("server returned unexpected HTTP status {0}")]
    UnexpectedStatus(u16),
    /// MX `ErrPageInternalServerError`.
    #[error("page returned internal server error (HTTP 500)")]
    PageInternalServerError,
    /// MX `ErrRequestFailed`: network/TLS/proxy error.
    #[error("failed to send request: {0}")]
    RequestFailed(String),
    /// MX `ErrResponseReadFailed`.
    #[error("failed to read response body: {0}")]
    ResponseReadFailed(String),
    /// MX `ErrMaxRetriesReached`.
    #[error("maximum retries reached: {0}")]
    MaxRetriesReached(Box<HttpError>),
    /// MX `ErrTooManyRedirects`.
    #[error("too many redirects")]
    TooManyRedirects,
    /// MX `ErrVersionIDNotFound`.
    #[error("Lightspeed version ID not found in the messages page")]
    VersionIdNotFound,
    /// MX `types.ErrorResponse` returned in a JSON body (`{"error": 1357001, ...}`).
    #[error("Facebook error {code}: {description}")]
    Api {
        code: i64,
        summary: String,
        description: String,
        redirect_to: String,
    },
}

/// MX `types.ErrPleaseLogIn`.
pub const ERROR_CODE_PLEASE_LOG_IN: i64 = 1357001;
/// MX `types.ErrPleaseReloadPage`.
pub const ERROR_CODE_PLEASE_RELOAD_PAGE: i64 = 1357004;

impl HttpError {
    /// The cookies are not valid any more: the user must log in again.
    pub fn is_session_expired(&self) -> bool {
        match self {
            HttpError::TokenInvalidated(_) => true,
            HttpError::Api { code, .. } => *code == ERROR_CODE_PLEASE_LOG_IN,
            HttpError::MaxRetriesReached(inner) => inner.is_session_expired(),
            _ => false,
        }
    }

    /// MX `IsPermanentRequestError`: retrying will not help.
    pub fn is_permanent(&self) -> bool {
        match self {
            HttpError::TokenInvalidated(_)
            | HttpError::ChallengeRequired { .. }
            | HttpError::CheckpointRequired { .. }
            | HttpError::ConsentRequired { .. }
            | HttpError::AccountSuspended { .. }
            | HttpError::RateLimited
            | HttpError::TooManyRedirects => true,
            HttpError::MaxRetriesReached(inner) => inner.is_permanent(),
            _ => false,
        }
    }

    /// The account needs an action on the website (challenge, checkpoint, consent, suspended).
    pub fn needs_user_action(&self) -> bool {
        matches!(
            self,
            HttpError::ChallengeRequired { .. }
                | HttpError::CheckpointRequired { .. }
                | HttpError::ConsentRequired { .. }
                | HttpError::AccountSuspended { .. }
        )
    }

    /// MX `GetErrorRedirectURL`.
    pub fn redirect_url(&self) -> Option<&str> {
        match self {
            HttpError::ChallengeRequired { url }
            | HttpError::CheckpointRequired { url }
            | HttpError::ConsentRequired { url }
            | HttpError::AccountSuspended { url } => Some(url),
            _ => None,
        }
    }
}

/// True if `err` (anywhere in its chain) means the cookies are expired or not logged in.
pub fn is_session_expired(err: &anyhow::Error) -> bool {
    err.chain()
        .filter_map(|e| e.downcast_ref::<HttpError>())
        .any(HttpError::is_session_expired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn session_expired_detection() {
        let e = HttpError::TokenInvalidated("redirected to /login.php".into());
        assert!(e.is_session_expired() && e.is_permanent());
        assert!(e.to_string().starts_with("session expired"));
        let wrapped: anyhow::Error = Err::<(), _>(e).context("failed to load inbox").unwrap_err();
        assert!(is_session_expired(&wrapped));
        let other = anyhow::Error::new(HttpError::UnexpectedStatus(404));
        assert!(!is_session_expired(&other));
        let api = HttpError::Api {
            code: ERROR_CODE_PLEASE_LOG_IN,
            summary: String::new(),
            description: "Please log in".into(),
            redirect_to: String::new(),
        };
        assert!(api.is_session_expired());
        let retries = HttpError::MaxRetriesReached(Box::new(HttpError::RequestFailed("x".into())));
        assert!(!retries.is_permanent());
        let c = HttpError::ChallengeRequired { url: "u".into() };
        assert_eq!(c.redirect_url(), Some("u"));
        assert!(c.needs_user_action());
    }
}
