//! Signing in: with what the settings name, what whoever opens answers for the rest, and what a failure is called.

use bohio_api::ask::text;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Map, Status};
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};

use crate::protocol::{Access, Account, Error};
use crate::{Controller, refuse, whole_password, whole_user};

/// How long one look at a standing question waits.
const SLICE_MS: u64 = 250;
/// How often a person may answer before the opening is given up.
const ATTEMPTS: u32 = 3;

/// `why` of the controller `name`, as a person is told it.
pub(crate) fn failure(name: &str, why: Error) -> ProviderError {
    let (status, words) = match why {
        Error::Silent => (
            Status::GUATIAO_ERR_GONE,
            "nothing answers. See that the address is the management controller's, that it can be reached, and that \
             IPMI over LAN is switched on there"
                .to_owned(),
        ),
        Error::NoLan => (
            Status::GUATIAO_ERR_UNSUPPORTED,
            "it answers, but not to IPMI over LAN. Switch that on in the controller's settings".to_owned(),
        ),
        Error::NotIpmi2 => (
            Status::GUATIAO_ERR_UNSUPPORTED,
            "it answers, but does no IPMI 2.0, which an encrypted sign-in takes".to_owned(),
        ),
        Error::NoSuchUser => (
            Status::GUATIAO_ERR_REFUSED,
            "it knows no such account for signing in over the network".to_owned(),
        ),
        Error::WrongPassword => (
            Status::GUATIAO_ERR_REFUSED,
            "it did not accept the sign-in: the account or the password is wrong".to_owned(),
        ),
        Error::Unproven => (
            Status::GUATIAO_ERR_REFUSED,
            "it did not show that it knows the password. Somebody may be in its place".to_owned(),
        ),
        Error::Privilege => (
            Status::GUATIAO_ERR_REFUSED,
            "the privilege is too low: the account may not do this at the privilege asked for. Ask for a lower one, or \
             raise the account's on the controller"
                .to_owned(),
        ),
        Error::ConsoleOff => (
            Status::GUATIAO_ERR_REFUSED,
            "serial over LAN is switched off, on the controller or for this account".to_owned(),
        ),
        Error::ConsoleBusy => (
            Status::GUATIAO_ERR_BUSY,
            "the console is in use by somebody else, and is not taken from them".to_owned(),
        ),
        Error::NoSlot => (
            Status::GUATIAO_ERR_BUSY,
            "it has no session free: too many are open on it. One that was left behind ends after about a minute"
                .to_owned(),
        ),
        Error::Lost | Error::Network(_) | Error::Malformed(_) => {
            (Status::GUATIAO_ERR_GONE, why.to_string())
        }
        Error::KeyNeeded | Error::SuiteRefused(_) | Error::NoSuite => {
            (Status::GUATIAO_ERR_UNSUPPORTED, why.to_string())
        }
        Error::Weakened | Error::Status { .. } | Error::Completion { .. } => {
            (Status::GUATIAO_ERR_REFUSED, why.to_string())
        }
    };
    ProviderError::new(status, &format!("{name}: {words}"))
}

/// Puts `question` and waits for its answer.
fn put(asker: &Object<dyn Asker>, question: Question) -> Result<Option<Map>, ProviderError> {
    let asked = asker.ask(question)?;
    loop {
        match asked.outcome(SLICE_MS)?.as_deref() {
            None => {}
            Some(word::ANSWERED) => return asked.values().map(Some),
            Some(_) => return Ok(None),
        }
    }
}

/// The user name and password: the settings', and an answer for what they lack.
fn credentials(
    controller: &Controller,
    asker: &Object<dyn Asker>,
    again: bool,
) -> Result<(String, String), ProviderError> {
    let name = controller.name();
    let (user, password) = (controller.user.as_deref(), controller.password.as_deref());
    if let (Some(user), Some(password)) = (user, password) {
        return Ok((user.to_owned(), password.to_owned()));
    }
    let mut fields = Vec::new();
    if user.is_none() {
        fields.push(("username", "User name", false));
    }
    if password.is_none() {
        fields.push(("password", "Password", true));
    }
    let title = match user {
        Some(user) => format!("The password of {user}"),
        None => "Sign in".to_owned(),
    };
    let detail = if again {
        format!("{name}. The controller refused the last answer")
    } else {
        name.clone()
    };
    let question = Question::new(word::PASSWORD, &title)
        .at(&name, user.unwrap_or_default())
        .again(again)
        .detail(&detail)
        .filling(&fields)
        .map_err(|why| refuse(&format!("the question cannot be put: {why}")))?;
    let Some(values) = put(asker, question)? else {
        return Err(ProviderError::new(
            Status::GUATIAO_ERR_REFUSED,
            &format!("{name} wants a password, and none was given"),
        ));
    };
    let answered = |key| text(&values, key).unwrap_or_default().to_owned();
    let user = user.map_or_else(|| answered("username"), str::to_owned);
    let password = password.map_or_else(|| answered("password"), str::to_owned);
    whole_user(&user)?;
    whole_password(&password)?;
    Ok((user, password))
}

/// Does `sign_in` with the account of the settings, or the one asked for. An answer that was turned down is asked for
/// again.
pub(crate) fn signed_in<T>(
    controller: &Controller,
    asker: &Object<dyn Asker>,
    sign_in: impl Fn(&Access<'_>) -> Result<T, Error>,
) -> Result<T, ProviderError> {
    let asks = controller.user.is_none() || controller.password.is_none();
    let mut attempt = 1;
    loop {
        let (user, password) = credentials(controller, asker, attempt > 1)?;
        let access = Access {
            account: Account {
                user: &user,
                password: password.as_bytes(),
            },
            level: controller.level,
            suite: controller.suite,
        };
        match sign_in(&access) {
            Err(Error::NoSuchUser | Error::WrongPassword) if asks && attempt < ATTEMPTS => {
                attempt += 1;
            }
            Err(why) => return Err(failure(&controller.name(), why)),
            Ok(done) => return Ok(done),
        }
    }
}
