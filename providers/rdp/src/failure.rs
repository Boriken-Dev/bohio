//! Why signing in failed, in words a person can act on.

use std::fmt::Write as _;

use ironrdp_connector::sspi::ErrorKind;
use ironrdp_connector::{ConnectorError, ConnectorErrorKind};
use ironrdp_pdu::nego::FailureCode;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The account or the password was turned down, and another one may do.
    Password(String),
    /// Signing in is refused, and no password changes that.
    Refused(String),
    /// The account itself is refused, whatever it would do: locked, disabled or out of date.
    Account(String),
    /// Anything else: the connection did not come about.
    Broken(String),
}

const WRONG: &str = "the user name or the password is wrong";
const LOCKED: &str = "the account is locked";
const DISABLED: &str = "the account is disabled";
const EXPIRED: &str = "the password has expired: it is changed at the machine first";
const NOT_REMOTE: &str = "the account is not allowed to sign in remotely here";
const NO_NLA: &str = "network level authentication was refused";

/// `error` with everything that led to it.
pub(crate) fn chain(error: &dyn std::error::Error) -> String {
    let mut words = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        let _ = write!(words, ": {cause}");
        next = cause.source();
    }
    words
}

/// What the status that Windows sends with a failed sign-in means.
fn status(code: u32) -> Failure {
    let refused = |words: &str| Failure::Refused(words.to_owned());
    match code {
        // LOGON_FAILURE, WRONG_PASSWORD, NO_SUCH_USER.
        0xC000_006D | 0xC000_006A | 0xC000_0064 => Failure::Password(WRONG.to_owned()),
        0xC000_0234 => Failure::Account(LOCKED.to_owned()),
        0xC000_0072 => Failure::Account(DISABLED.to_owned()),
        0xC000_0193 => Failure::Account("the account has expired".to_owned()),
        // PASSWORD_EXPIRED, PASSWORD_MUST_CHANGE.
        0xC000_0071 | 0xC000_0224 => Failure::Account(EXPIRED.to_owned()),
        // LOGON_TYPE_NOT_GRANTED, ACCOUNT_RESTRICTION, LOGON_HOURS, WORKSTATION, ACCESS_DENIED.
        0xC000_015B | 0xC000_006E | 0xC000_006F | 0xC000_0070 | 0xC000_0022 => refused(NOT_REMOTE),
        // NOT_SUPPORTED, NTLM_BLOCKED.
        0xC000_00BB | 0xC000_0418 => {
            Failure::Refused(format!("{NO_NLA}: the machine takes no NTLM"))
        }
        code => Failure::Refused(format!(
            "the server refused the sign-in (status 0x{code:08x})"
        )),
    }
}

pub(crate) fn of(error: &ConnectorError) -> Failure {
    match error.kind() {
        ConnectorErrorKind::Credssp(sign_in) => {
            if let Some(code) = sign_in.nstatus {
                return status(code.0);
            }
            // A Kerberos server's refusals differ only in their description.
            let described = sign_in.description.to_ascii_lowercase();
            if described.contains("pre-authentication information was invalid")
                || described.contains("client not found")
                || sign_in.error_type == ErrorKind::LogonDenied
            {
                Failure::Password(WRONG.to_owned())
            } else if described.contains("revoked") {
                Failure::Account("the account is locked or disabled".to_owned())
            } else if described.contains("password has expired") {
                Failure::Account(EXPIRED.to_owned())
            } else if sign_in.error_type == ErrorKind::NoAuthenticatingAuthority {
                Failure::Broken(format!(
                    "the Kerberos server could not be reached: {}",
                    sign_in.description
                ))
            } else {
                Failure::Refused(format!("signing in failed: {}", sign_in.description))
            }
        }
        ConnectorErrorKind::AccessDenied => Failure::Refused(NOT_REMOTE.to_owned()),
        ConnectorErrorKind::Negotiation(failure) => match failure.code() {
            FailureCode::SSL_NOT_ALLOWED_BY_SERVER | FailureCode::SSL_CERT_NOT_ON_SERVER => {
                Failure::Refused(format!("{NO_NLA}: the server does not offer it"))
            }
            _ => Failure::Refused(format!("{NO_NLA}: {failure}")),
        },
        _ => Failure::Broken(chain(error)),
    }
}

#[cfg(test)]
mod tests {
    use ironrdp_connector::sspi;

    use super::*;

    fn told(kind: ErrorKind, description: &str, code: Option<u32>) -> Failure {
        let mut error = sspi::Error::new(kind, description.to_owned());
        error.nstatus = code.map(sspi::credssp::NStatusCode);
        of(&ConnectorError::new(
            "CredSSP",
            ConnectorErrorKind::Credssp(error),
        ))
    }

    #[test]
    fn what_windows_says_is_kept_apart() {
        let of_status = |code| told(ErrorKind::InvalidToken, "", Some(code));
        assert_eq!(of_status(0xC000_006D), Failure::Password(WRONG.to_owned()));
        for (code, words) in [
            (0xC000_0234, "locked"),
            (0xC000_0072, "disabled"),
            (0xC000_0071, "expired"),
            (0xC000_015B, "remotely"),
            (0xC000_0418, "authentication"),
            (0xC000_1234, "0xc0001234"),
        ] {
            let (Failure::Refused(told) | Failure::Account(told)) = of_status(code) else {
                panic!("{code:#x} asks again");
            };
            assert!(told.contains(words), "{told}");
        }
    }

    #[test]
    fn what_a_kerberos_server_says_is_kept_apart() {
        let kind = ErrorKind::KdcInvalidRequest;
        let wrong = told(kind, "The pre-authentication information was invalid", None);
        assert_eq!(wrong, Failure::Password(WRONG.to_owned()));
        for (description, words) in [
            ("clients credentials have been revoked", "locked"),
            ("password has expired; change password to reset", "expired"),
        ] {
            let Failure::Account(told) = told(ErrorKind::UnknownCredentials, description, None)
            else {
                panic!("{description} asks again");
            };
            assert!(told.contains(words), "{told}");
        }
        assert!(matches!(
            told(ErrorKind::NoAuthenticatingAuthority, "no answer", None),
            Failure::Broken(_)
        ));
    }
}
