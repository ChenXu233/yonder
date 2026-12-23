//! Pure login/restore state, error types and classification policy.
//!
//! No globals are mutated here: texts are selected with `text_for(lang)` so
//! tests can verify both Chinese and English deterministically in parallel.

use crate::cert_pin::ServerCertInfo;
use crate::login_strings::{LoginStrings, UiLang, text_for};
use farwing_client_core::account::api::{ApiFailure, ErrorCode};
use farwing_client_core::i18n::{Language, messages};
use std::time::{Duration, Instant};

pub(crate) fn ui_lang(lang: Language) -> UiLang {
    match lang {
        Language::ZhCn => UiLang::Zh,
        Language::En => UiLang::En,
    }
}

pub(crate) fn strings_for(lang: Language) -> &'static LoginStrings {
    text_for(ui_lang(lang))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthStage {
    Connecting,
    RegisteringDevice,
    VerifyingAccount,
    LoadingDevices,
    Restoring,
}

pub(crate) fn stage_text(stage: AuthStage, lang: Language) -> &'static str {
    let s = strings_for(lang);
    match stage {
        AuthStage::Connecting => s.stage_connecting,
        AuthStage::RegisteringDevice => s.stage_registering,
        AuthStage::VerifyingAccount => s.stage_verifying,
        AuthStage::LoadingDevices => s.stage_loading,
        AuthStage::Restoring => s.stage_restoring,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldTarget {
    Server,
    Username,
    Password,
    CertCard,
    Status,
}

#[derive(Debug)]
pub(crate) enum LoginError {
    InvalidAddress,
    InvalidUsername,
    InvalidPassword,
    Timeout,
    Unreachable,
    TlsUntrusted {
        info: Option<Box<ServerCertInfo>>,
    },
    PinChanged {
        expected: String,
        info: Option<Box<ServerCertInfo>>,
    },
    CredentialsRejected,
    Api(ApiFailure),
    Local(String),
    Cancelled,
}

impl LoginError {
    pub(crate) fn field_target(&self) -> FieldTarget {
        match self {
            Self::InvalidAddress => FieldTarget::Server,
            Self::InvalidUsername => FieldTarget::Username,
            Self::InvalidPassword => FieldTarget::Password,
            Self::CredentialsRejected => FieldTarget::Password,
            Self::TlsUntrusted { .. } | Self::PinChanged { .. } => FieldTarget::CertCard,
            _ => FieldTarget::Status,
        }
    }

    pub(crate) fn text(&self, lang: Language) -> String {
        let s = strings_for(lang);
        match self {
            Self::InvalidAddress => s.server_address_invalid.to_owned(),
            Self::InvalidUsername => s.username_invalid.to_owned(),
            Self::InvalidPassword => s.password_invalid.to_owned(),
            Self::Timeout => s.network_timeout.to_owned(),
            Self::Unreachable => s.network_unreachable.to_owned(),
            Self::TlsUntrusted { .. } => s.cert_untrusted_hint.to_owned(),
            Self::PinChanged { .. } => s.cert_changed_hint.to_owned(),
            Self::CredentialsRejected => s.credentials_rejected.to_owned(),
            Self::Api(f) => messages(lang)
                .errors
                .text(f.code, f.reason.as_deref(), &f.details),
            Self::Local(_) => s.login_failed_generic.to_owned(),
            Self::Cancelled => s.cancelled_notice.to_owned(),
        }
    }

    pub(crate) fn detail(&self) -> Option<&str> {
        match self {
            Self::Local(d) => Some(d),
            Self::Api(f) => Some(&f.message),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum RestoreError {
    Rejected {
        status: u16,
    },
    /// Empty, unreadable or locally invalidated saved session (unit variant).
    InvalidSession,
    /// Server or network not reachable right now; saved token may still be fine.
    Unreachable,
    /// Local server address/configuration is invalid (not `Unreachable`).
    LocalConfig,
    TlsUntrusted {
        info: Option<Box<ServerCertInfo>>,
    },
    PinChanged {
        expected: String,
        info: Option<Box<ServerCertInfo>>,
    },
    /// Server answered with a non-auth, non-network error (e.g. HTTP 5xx/400);
    /// keep the saved session and let the user retry.
    ServerError {
        status: u16,
    },
    Cancelled,
}

impl RestoreError {
    pub(crate) fn text(&self, lang: Language) -> String {
        let s = strings_for(lang);
        match self {
            Self::Rejected { status } => (s.session_expired_http)(*status),
            Self::InvalidSession => s.bad_saved_session.to_owned(),
            Self::Unreachable => s.restore_unreachable.to_owned(),
            Self::LocalConfig => s.server_address_invalid.to_owned(),
            Self::TlsUntrusted { .. } => s.cert_untrusted_hint.to_owned(),
            Self::PinChanged { .. } => s.cert_changed_hint.to_owned(),
            Self::ServerError { status } if *status >= 500 => s.network_unreachable.to_owned(),
            Self::ServerError { .. } => s.login_failed_generic.to_owned(),
            Self::Cancelled => s.cancelled_notice.to_owned(),
        }
    }

    pub(crate) fn session_should_be_cleared(&self) -> bool {
        matches!(self, Self::Rejected { .. } | Self::InvalidSession)
    }
}

#[derive(Debug)]
pub(crate) enum ListError {
    AuthExpired { status: u16 },
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresenceStatus {
    Connecting,
    Online,
    Offline,
    AuthExpired,
}

/// True when an API error retires a saved account session: `retires_account()`,
/// `invalid_device()` or HTTP 401/403. Walks the anyhow context chain by type.
pub(crate) fn retires_session(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ApiFailure>())
        .is_some_and(|f| f.retires_account() || f.invalid_device() || matches!(f.status, 401 | 403))
}

pub(crate) fn api_status_of(error: &anyhow::Error) -> u16 {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ApiFailure>())
        .map_or(0, |f| f.status)
}

pub(crate) fn api_is_timeout(f: &ApiFailure) -> bool {
    f.code == ErrorCode::Timeout
        || f.reason.as_deref() == Some(farwing_protocol::error::reason::TIMED_OUT)
}

pub(crate) fn api_is_pin_changed(f: &ApiFailure) -> bool {
    f.code == ErrorCode::Network
        && f.reason.as_deref() == Some(farwing_protocol::error::reason::SERVER_CERTIFICATE_CHANGED)
}

/// True for `login()` rejections that belong on the password field (wrong
/// username/password), never confused with device signature or network errors.
pub(crate) fn api_is_bad_credentials(f: &ApiFailure) -> bool {
    use farwing_protocol::error::reason;
    f.reason.as_deref() == Some(reason::LOGIN_FAILED)
        || f.reason.as_deref() == Some(reason::PASSWORD_INCORRECT)
        || f.code == ErrorCode::Unauthorized
}

/// One-shot delayed retry budget: at most one automatic retry per episode.
pub(crate) fn schedule_auto_retry(
    now: Instant,
    already_used: bool,
    delay: Duration,
) -> (Option<Instant>, bool) {
    if already_used {
        (None, true)
    } else {
        (Some(now + delay), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_client_core::i18n::{self, Language};
    use serde_json::Value;

    fn sample_cert() -> ServerCertInfo {
        ServerCertInfo {
            origin: "https://example.com".into(),
            sha256: "ab".repeat(32),
            subject: "CN=example".into(),
            issuer: "CN=example".into(),
            not_before_unix: 0,
            not_after_unix: 2_000_000_000,
            trusted_by_system: false,
        }
    }

    #[test]
    fn retires_session_uses_codes_status_and_reason_not_text() {
        for (code, status, retired) in [
            (ErrorCode::Unauthorized, 401, true),
            (ErrorCode::SessionRevoked, 401, true),
            (ErrorCode::DeviceMismatch, 401, true),
            (ErrorCode::Forbidden, 403, true),
            (ErrorCode::DeviceUnauthorized, 401, true),
            (ErrorCode::BadRequest, 400, false),
            (ErrorCode::RateLimited, 429, false),
            (ErrorCode::Internal, 500, false),
            (ErrorCode::Network, 0, false),
        ] {
            let mut f = ApiFailure::new(code, "untranslated raw message");
            f.status = status;
            let e: anyhow::Error = f.into();
            let e = e.context("outer context");
            assert_eq!(retires_session(&e), retired, "{code:?} {status}");
        }
        let _ = i18n::language();
    }

    #[test]
    fn login_error_text_is_pure_per_language_for_all_variants() {
        let errs = [
            LoginError::InvalidAddress,
            LoginError::InvalidUsername,
            LoginError::InvalidPassword,
            LoginError::Timeout,
            LoginError::Unreachable,
            LoginError::TlsUntrusted { info: None },
            LoginError::PinChanged {
                expected: "ab".repeat(32),
                info: Some(Box::new(sample_cert())),
            },
            LoginError::CredentialsRejected,
            LoginError::Api(ApiFailure::new(
                ErrorCode::BadRequest,
                "server developer text",
            )),
            LoginError::Local("english io error detail".into()),
            LoginError::Cancelled,
        ];
        let before = i18n::language();
        for e in &errs {
            let zh = e.text(Language::ZhCn);
            let en = e.text(Language::En);
            assert!(!zh.is_empty() && !en.is_empty());
            assert_ne!(zh, en, "must have distinct zh/en text for {e:?}");
            if matches!(e, LoginError::Local(_)) {
                assert_eq!(en, strings_for(Language::En).login_failed_generic);
            }
        }
        // ApiFailure text comes from client-core's per-language messages, not global i18n.
        let e = LoginError::Api(ApiFailure::new(ErrorCode::BadRequest, "raw"));
        for lang in [Language::ZhCn, Language::En] {
            let expected = messages(lang)
                .errors
                .text(ErrorCode::BadRequest, None, &Value::Null);
            assert_eq!(e.text(lang), expected);
        }
        assert_eq!(
            i18n::language(),
            before,
            "global language must not be touched"
        );
    }

    #[test]
    fn field_target_and_auto_retry_budget() {
        assert_eq!(
            LoginError::InvalidAddress.field_target(),
            FieldTarget::Server
        );
        assert_eq!(
            LoginError::InvalidUsername.field_target(),
            FieldTarget::Username
        );
        assert_eq!(
            LoginError::CredentialsRejected.field_target(),
            FieldTarget::Password
        );
        assert_eq!(
            LoginError::TlsUntrusted { info: None }.field_target(),
            FieldTarget::CertCard
        );
        let now = Instant::now();
        let delay = Duration::from_secs(4);
        let (first, used) = schedule_auto_retry(now, false, delay);
        assert_eq!(first, Some(now + delay));
        assert!(used);
        let (second, still_used) = schedule_auto_retry(now + delay, used, delay);
        assert!(second.is_none());
        assert!(still_used);
    }
}
