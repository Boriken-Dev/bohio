// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The server's answers as the kind's failures, told from the status and never from a message's text; and which of them
//! refuse a sign-in.

use bohio_api::files::{failure, word};
use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;
use smb2::Error;
use smb2::types::status::NtStatus;

/// Statuses smb2 gives no name to (MS-ERREF 2.3).
const OBJECT_PATH_SYNTAX_BAD: NtStatus = NtStatus(0xC000_003B);
const NO_LOGON_SERVERS: NtStatus = NtStatus(0xC000_005E);
const PRIVILEGE_NOT_HELD: NtStatus = NtStatus(0xC000_0061);
const MEDIA_WRITE_PROTECTED: NtStatus = NtStatus(0xC000_00A2);
const NOT_SAME_DEVICE: NtStatus = NtStatus(0xC000_00D4);
const NAME_TOO_LONG: NtStatus = NtStatus(0xC000_0106);

/// The word of a refusal of a request.
pub(crate) fn word_of(status: NtStatus) -> &'static str {
    match status {
        NtStatus::OBJECT_NAME_NOT_FOUND
        | NtStatus::OBJECT_PATH_NOT_FOUND
        | NtStatus::NO_SUCH_FILE
        | NtStatus::NOT_FOUND
        | NtStatus::BAD_NETWORK_NAME
        | NtStatus::BAD_NETWORK_PATH => word::NOT_FOUND,
        NtStatus::ACCESS_DENIED
        | NtStatus::CANNOT_DELETE
        | PRIVILEGE_NOT_HELD
        | MEDIA_WRITE_PROTECTED => word::DENIED,
        NtStatus::OBJECT_NAME_COLLISION => word::EXISTS,
        NtStatus::NOT_A_DIRECTORY => word::NOT_A_DIRECTORY,
        NtStatus::FILE_IS_A_DIRECTORY => word::IS_A_DIRECTORY,
        NtStatus::DIRECTORY_NOT_EMPTY => word::NOT_EMPTY,
        NtStatus::OBJECT_NAME_INVALID
        | NtStatus::INVALID_PARAMETER
        | OBJECT_PATH_SYNTAX_BAD
        | NAME_TOO_LONG => word::INVALID,
        // A link the server will not follow for a client, and a name another server holds (DFS), are not served.
        NtStatus::NOT_SUPPORTED
        | NtStatus::NOT_IMPLEMENTED
        | NtStatus::INVALID_DEVICE_REQUEST
        | NtStatus::INVALID_INFO_CLASS
        | NtStatus::STOPPED_ON_SYMLINK
        | NtStatus::PATH_NOT_COVERED => word::UNSUPPORTED,
        NOT_SAME_DEVICE => word::CROSSES_DEVICES,
        _ => word::IO,
    }
}

/// A failed request: what to tell the caller, and whether the connection is gone and must be made again.
#[derive(Debug)]
pub(crate) struct Fail {
    pub error: ProviderError,
    pub lost: bool,
}

impl From<ProviderError> for Fail {
    fn from(error: ProviderError) -> Self {
        Self { error, lost: false }
    }
}

fn lost(why: &str) -> Fail {
    Fail {
        error: unavailable(&format!("the connection to the server was lost: {why}")),
        lost: true,
    }
}

/// The server answered `status` to `what`.
pub(crate) fn of_status(status: NtStatus, what: &str) -> Fail {
    match status {
        NtStatus::NETWORK_NAME_DELETED
        | NtStatus::USER_SESSION_DELETED
        | NtStatus::NETWORK_SESSION_EXPIRED => lost(&format!("{what}: {status}")),
        _ => failure(word_of(status), &format!("{what}: {status}")).into(),
    }
}

/// A request that smb2 could not complete.
pub(crate) fn of_smb(error: &Error, what: &str) -> Fail {
    match error {
        Error::Protocol { status, .. } => of_status(*status, what),
        Error::Timeout => failure(
            word::IO,
            &format!("{what}: the server did not answer in time"),
        )
        .into(),
        Error::Disconnected
        | Error::SessionExpired
        | Error::ServerUnresponsive { .. }
        | Error::SendFailed { .. }
        | Error::HandleInvalidated { .. }
        | Error::Io(_) => lost(&format!("{what}: {error}")),
        _ => failure(word::IO, &format!("{what}: {error}")).into(),
    }
}

/// Whether a failed sign-in is the server judging the account, so it is not to be asked again: accounts lock.
///
/// Every answer of the server is a judgement unless it says the server could not look. A connection that failed or a
/// server that stayed silent judged nothing.
pub(crate) fn refuses_sign_in(error: &Error) -> bool {
    match error {
        Error::Protocol { status, .. } => !matches!(
            *status,
            NO_LOGON_SERVERS
                | NtStatus::INSUFFICIENT_RESOURCES
                | NtStatus::INSUFF_SERVER_RESOURCES
                | NtStatus::REQUEST_NOT_ACCEPTED
        ),
        Error::Auth { .. } | Error::GuestSessionRefused { .. } | Error::SignatureInvalid { .. } => {
            true
        }
        _ => false,
    }
}

/// Whether the server turned down the password or the account itself, rather than what the account may do.
pub(crate) fn rejects_password(error: &Error) -> bool {
    matches!(error, Error::Protocol { status, .. } if matches!(status.0,
        // WRONG_PASSWORD, NO_SUCH_USER, LOGON_FAILURE, ACCOUNT_LOCKED_OUT.
        0xC000_006A | 0xC000_0064 | 0xC000_006D | 0xC000_0234
        // ACCOUNT_DISABLED, ACCOUNT_EXPIRED, PASSWORD_EXPIRED, PASSWORD_MUST_CHANGE.
        | 0xC000_0072 | 0xC000_0193 | 0xC000_0071 | 0xC000_0224))
}

#[cfg(test)]
mod tests {
    use bohio_api::files::{failure_kind, word};
    use bohio_api::guatiao::Status;
    use smb2::Error;
    use smb2::types::Command;
    use smb2::types::status::NtStatus;

    use super::{NO_LOGON_SERVERS, of_smb, of_status, refuses_sign_in, word_of};

    #[test]
    fn a_status_has_its_word() {
        for (status, expected) in [
            (NtStatus::OBJECT_NAME_NOT_FOUND, word::NOT_FOUND),
            (NtStatus::OBJECT_PATH_NOT_FOUND, word::NOT_FOUND),
            (NtStatus::ACCESS_DENIED, word::DENIED),
            (NtStatus::OBJECT_NAME_COLLISION, word::EXISTS),
            (NtStatus::NOT_A_DIRECTORY, word::NOT_A_DIRECTORY),
            (NtStatus::FILE_IS_A_DIRECTORY, word::IS_A_DIRECTORY),
            (NtStatus::DIRECTORY_NOT_EMPTY, word::NOT_EMPTY),
            (NtStatus::OBJECT_NAME_INVALID, word::INVALID),
            (NtStatus::STOPPED_ON_SYMLINK, word::UNSUPPORTED),
            (NtStatus::PATH_NOT_COVERED, word::UNSUPPORTED),
            (NtStatus::SHARING_VIOLATION, word::IO),
            (NtStatus::DISK_FULL, word::IO),
        ] {
            assert_eq!(word_of(status), expected, "{status}");
        }
    }

    #[test]
    fn a_folder_that_is_not_empty_is_told_from_its_status() {
        let error = Error::Protocol {
            status: NtStatus::DIRECTORY_NOT_EMPTY,
            command: Command::SetInfo,
        };
        let fail = of_smb(&error, "remove");
        assert_eq!(failure_kind(&fail.error), Some(word::NOT_EMPTY));
        assert!(!fail.lost);
    }

    #[test]
    fn a_lost_connection_says_so_and_is_made_again() {
        for fail in [
            of_smb(&Error::Disconnected, "read"),
            of_smb(&Error::SessionExpired, "read"),
            of_status(NtStatus::NETWORK_NAME_DELETED, "read"),
            of_status(NtStatus::USER_SESSION_DELETED, "read"),
        ] {
            assert!(fail.lost);
            assert_eq!(fail.error.status, Status::GUATIAO_ERR_GONE);
            assert!(fail.error.message().contains("lost"), "{:?}", fail.error);
        }
    }

    #[test]
    fn an_answer_refuses_a_sign_in_and_silence_does_not() {
        let answer = |status| Error::Protocol {
            status,
            command: Command::SessionSetup,
        };
        for status in [
            NtStatus::LOGON_FAILURE,
            NtStatus::ACCOUNT_LOCKED_OUT,
            NtStatus::ACCOUNT_DISABLED,
            NtStatus::PASSWORD_EXPIRED,
            NtStatus::ACCESS_DENIED,
            NtStatus(0xC000_0FFF),
        ] {
            assert!(refuses_sign_in(&answer(status)), "{status}");
        }
        assert!(refuses_sign_in(&Error::Auth {
            message: "no".to_owned()
        }));
        for error in [
            answer(NO_LOGON_SERVERS),
            answer(NtStatus::INSUFFICIENT_RESOURCES),
            Error::Disconnected,
            Error::Timeout,
        ] {
            assert!(!refuses_sign_in(&error), "{error}");
        }
    }
}
