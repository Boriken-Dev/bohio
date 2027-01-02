// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Asking whoever opens a terminal: whether the host is the one that is meant, a passphrase, a password, and what the host
//! itself wants to know.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bohio_api::ask::text;
use bohio_api::guatiao::Map;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::vocab::ask as word;
use bohio_api::{Asker, Question};
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{Error as KeyError, PrivateKey, load_secret_key};
use russh::{MethodKind, MethodSet};

use crate::link::{Client, lock};

/// How often a standing question is looked at, and so how long it outlives an opening that was given up.
const SLICE: Duration = Duration::from_millis(250);

/// How many wrong answers a passphrase or a login takes. A server closes the connection after a few of its own.
const TRIES: usize = 3;

/// Why a question has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unanswered {
    /// Whoever was asked does not answer it, or nobody is there: what can be tried without it still is.
    Declined,
    /// The opening is over.
    Over(&'static str),
}

/// How long somebody was waited for, and since when somebody is.
#[derive(Default)]
pub(crate) struct Stood(Mutex<(Duration, Option<Instant>)>);

impl Stood {
    pub(crate) fn begin(&self) {
        lock(&self.0).1 = Some(Instant::now());
    }

    pub(crate) fn end(&self) {
        let mut stood = lock(&self.0);
        if let Some(since) = stood.1.take() {
            stood.0 += since.elapsed();
        }
    }

    fn so_far(&self) -> Duration {
        let (total, since) = *lock(&self.0);
        total + since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

/// Whoever opens, while a connection is made for them.
pub(crate) struct Asking {
    asker: Arc<Object<dyn Asker>>,
    /// How long questions have stood.
    stood: Stood,
    /// A question was left without an answer, or the host let nobody in with those it got.
    refused: Mutex<bool>,
}

impl Asking {
    pub(crate) fn new(asker: Object<dyn Asker>) -> Self {
        Self::of(Arc::new(asker))
    }

    /// One opening of the many that `asker` is asked for.
    pub(crate) fn of(asker: Arc<Object<dyn Asker>>) -> Self {
        Self {
            asker,
            stood: Stood::default(),
            refused: Mutex::new(false),
        }
    }

    pub(crate) fn who(&self) -> Result<String, ProviderError> {
        self.asker.who()
    }

    /// Whether the opening failed for want of an answer, or of a right one.
    pub(crate) fn refused(&self) -> bool {
        *lock(&self.refused)
    }

    /// The host was reached and lets nobody in.
    pub(crate) fn turned_away(&self) {
        *lock(&self.refused) = true;
    }

    /// Puts `question` and waits for its answer; `over` is asked now and then whether one still helps. Dropping the future
    /// withdraws the question.
    pub(crate) async fn put(
        &self,
        question: Question,
        over: impl Fn() -> bool,
    ) -> Result<Map, Unanswered> {
        self.stood.begin();
        let answer = self.wait(question, over).await;
        self.stood.end();
        if answer.is_err() {
            *lock(&self.refused) = true;
        }
        answer
    }

    async fn wait(&self, question: Question, over: impl Fn() -> bool) -> Result<Map, Unanswered> {
        const BROKEN: Unanswered = Unanswered::Over("the question could not be asked");
        let asker = Arc::clone(&self.asker);
        // Every call to the host may wait, which this runtime's own threads must not.
        let asked = tokio::task::spawn_blocking(move || asker.ask(question))
            .await
            .map_err(|_| BROKEN)?
            .map_err(|_| BROKEN)?;
        let asked = Arc::new(asked);
        let slice = u64::try_from(SLICE.as_millis()).unwrap_or(250);
        loop {
            let waiting = Arc::clone(&asked);
            let outcome = tokio::task::spawn_blocking(move || waiting.outcome(slice))
                .await
                .map_err(|_| BROKEN)?
                .map_err(|_| BROKEN)?;
            match outcome.as_deref() {
                None if over() => {
                    return Err(Unanswered::Over(
                        "the host closed the connection before the question was answered",
                    ));
                }
                None => {}
                Some(word::ANSWERED) => return asked.values().map_err(|_| BROKEN),
                Some(word::CANCELLED) => return Err(Unanswered::Over("it was given up")),
                Some(word::TIMED_OUT) => return Err(Unanswered::Over("nobody answered in time")),
                Some(_) => return Err(Unanswered::Declined),
            }
        }
    }
}

/// Runs `future` for at most `limit`, not counting the time questions stand nor that an agent is waited for. `None` when it took
/// longer.
pub(crate) async fn within<F: Future>(
    limit: Duration,
    asking: Option<&Asking>,
    agent: &Stood,
    future: F,
) -> Option<F::Output> {
    let start = Instant::now();
    let mut future = std::pin::pin!(future);
    loop {
        let stood = agent.so_far() + asking.map_or(Duration::ZERO, |asking| asking.stood.so_far());
        let left = limit.saturating_sub(start.elapsed().saturating_sub(stood));
        if left.is_zero() {
            return None;
        }
        if let Ok(output) = tokio::time::timeout(left, &mut future).await {
            return Some(output);
        }
    }
}

/// Opens the encrypted key at `path` with the passphrase that is given for it. `Ok(None)` when none is.
pub(crate) async fn unlock(
    asking: &Asking,
    path: &std::path::Path,
    over: impl Fn() -> bool,
) -> Result<Option<PrivateKey>, String> {
    let mut detail = path.display().to_string();
    let file = path.display().to_string();
    for attempt in 0..TRIES {
        let question = Question::new(word::PASSPHRASE, "The passphrase of a key")
            .detail(&detail)
            .key(&file)
            .again(attempt > 0)
            .filling(&[("passphrase", "Passphrase", true)])
            .map_err(|error| error.message().to_string())?;
        let values = match asking.put(question, &over).await {
            Ok(values) => values,
            Err(Unanswered::Declined) => return Ok(None),
            Err(Unanswered::Over(why)) => return Err(why.to_owned()),
        };
        match load_secret_key(path, text(&values, "passphrase")) {
            Ok(key) => return Ok(Some(key)),
            Err(KeyError::IO(error)) => return Err(format!("{}: {error}", path.display())),
            Err(_) => {
                detail = format!("{}: that passphrase does not open it", path.display());
            }
        }
    }
    Ok(None)
}

/// What one way of logging in came to.
enum Went {
    In,
    /// The host goes on with these ways; whether it took this one as a part of the login.
    On(MethodSet, bool),
    /// The host refused before asking anything.
    Unused(MethodSet),
}

/// Who logs in, and where: `machine` is `HOST:PORT`.
#[derive(Clone, Copy)]
pub(crate) struct Account<'a> {
    pub(crate) user: &'a str,
    pub(crate) machine: &'a str,
}

/// Logs in with what is asked: the host's own questions where it puts them, else a password. `said` is the host's banner,
/// and `left` what the host said it still takes, when it was tried before.
pub(crate) async fn login(
    handle: &mut Handle<Client>,
    asking: &Asking,
    account: Account<'_>,
    said: &Mutex<String>,
    left: Option<MethodSet>,
    tried: &mut Vec<String>,
) -> Result<bool, String> {
    let mut left = match left {
        Some(left) => left,
        None => match handle
            .authenticate_none(account.user)
            .await
            .map_err(|error| error.to_string())?
        {
            AuthResult::Success => return Ok(true),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        },
    };
    let mut refused = 0;
    let mut prompts = true;
    while refused < TRIES {
        let again = refused > 0;
        let went = if prompts && left.contains(&MethodKind::KeyboardInteractive) {
            answer(handle, asking, account, said, again).await?
        } else if left.contains(&MethodKind::Password) {
            password(handle, asking, account, said, again).await?
        } else {
            break;
        };
        match went {
            Some(Went::In) => return Ok(true),
            Some(Went::On(next, partial)) => {
                left = next;
                if !partial {
                    refused += 1;
                }
            }
            Some(Went::Unused(next)) => {
                left = next;
                prompts = false;
            }
            None => {
                tried.push("no password was given".to_owned());
                return Ok(false);
            }
        }
    }
    match refused {
        0 => {}
        1 => tried.push("the host refused the answer".to_owned()),
        _ => tried.push(format!("the host refused {refused} answers")),
    }
    Ok(false)
}

/// What the host said and nobody was shown yet: a question shows it once.
fn take(said: &Mutex<String>) -> String {
    std::mem::take(&mut *lock(said))
}

const AGAIN: &str = "The host refused the last answer";

async fn password(
    handle: &mut Handle<Client>,
    asking: &Asking,
    Account { user, machine }: Account<'_>,
    said: &Mutex<String>,
    again: bool,
) -> Result<Option<Went>, String> {
    let detail = if again {
        format!("{machine}. {AGAIN}")
    } else {
        machine.to_owned()
    };
    let question = Question::new(word::PASSWORD, &format!("The password of {user}"))
        .at(machine, user)
        .again(again)
        .detail(&detail)
        .said(Some(take(said)))
        .filling(&[("password", "Password", true)])
        .map_err(|error| error.message().to_string())?;
    let values = match asking.put(question, || handle.is_closed()).await {
        Ok(values) => values,
        Err(Unanswered::Declined) => return Ok(None),
        Err(Unanswered::Over(why)) => return Err(why.to_owned()),
    };
    let given = text(&values, "password").unwrap_or_default().to_owned();
    match handle.authenticate_password(user, given).await {
        Ok(AuthResult::Success) => Ok(Some(Went::In)),
        Ok(AuthResult::Failure {
            remaining_methods,
            partial_success,
        }) => Ok(Some(Went::On(remaining_methods, partial_success))),
        Err(error) => Err(error.to_string()),
    }
}

/// Whether a host that begins with the one hidden question `words` asks for the account's password, and not for a code or a new one.
fn is_password(words: &str) -> bool {
    let words = words.to_lowercase();
    let other = ["one-time", "one time", "otp", "new "];
    words.contains("password") && !other.iter().any(|other| words.contains(other))
}

/// Hands the host's own questions on, as many as it puts. One that begins with the password is a question for that, which can be
/// answered from a store.
async fn answer(
    handle: &mut Handle<Client>,
    asking: &Asking,
    Account { user, machine }: Account<'_>,
    said: &Mutex<String>,
    mut again: bool,
) -> Result<Option<Went>, String> {
    let mut detail = format!("Logging in as {user}");
    if again {
        detail = format!("{detail}. {AGAIN}");
    }
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await
        .map_err(|error| error.to_string())?;
    let mut asked = false;
    loop {
        let (name, instructions, prompts) = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(Some(Went::In)),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(Some(if asked || partial_success {
                    Went::On(remaining_methods, partial_success)
                } else {
                    Went::Unused(remaining_methods)
                }));
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => (name, instructions, prompts),
        };
        for words in [name, instructions] {
            if !words.trim().is_empty() {
                let mut said = lock(said);
                if !said.is_empty() {
                    said.push('\n');
                }
                said.push_str(words.trim_end());
            }
        }
        // With nothing to fill in there is nothing to ask: what it said goes with the next question.
        let mut answers = Vec::with_capacity(prompts.len());
        if !prompts.is_empty() {
            let plain =
                !asked && matches!(&prompts[..], [one] if !one.echo && is_password(&one.prompt));
            let names: Vec<String> = if plain {
                vec!["password".to_owned()]
            } else {
                (0..prompts.len()).map(|at| at.to_string()).collect()
            };
            let fields: Vec<(&str, &str, bool)> = names
                .iter()
                .zip(&prompts)
                .map(|(name, prompt)| {
                    let title = prompt.prompt.trim().trim_end_matches(':');
                    (name.as_str(), title, !prompt.echo)
                })
                .collect();
            let (kind, title) = if plain {
                (word::PASSWORD, format!("The password of {user}"))
            } else {
                (word::PROMPTS, format!("{machine} asks"))
            };
            let again = std::mem::take(&mut again);
            let beside = match (plain, again) {
                (true, true) => format!("{machine}. {AGAIN}"),
                (true, false) => machine.to_owned(),
                (false, _) => detail.clone(),
            };
            let question = Question::new(kind, &title)
                .at(machine, user)
                .again(again)
                .detail(&beside)
                .said(Some(take(said)))
                .filling(&fields)
                .map_err(|error| error.message().to_string())?;
            let values = match asking.put(question, || handle.is_closed()).await {
                Ok(values) => values,
                Err(Unanswered::Declined) => return Ok(None),
                Err(Unanswered::Over(why)) => return Err(why.to_owned()),
            };
            asked = true;
            detail = format!("Logging in as {user}");
            answers.extend(
                names
                    .iter()
                    .map(|name| text(&values, name).unwrap_or_default().to_owned()),
            );
        }
        reply = handle
            .authenticate_keyboard_interactive_respond(answers)
            .await
            .map_err(|error| error.to_string())?;
    }
}

#[cfg(test)]
mod tests {
    use super::is_password;

    #[test]
    fn only_the_accounts_password_is_taken_for_one() {
        for words in ["Password: ", "password for ana@attic:", "ana's Password:"] {
            assert!(is_password(words), "{words}");
        }
        let others = [
            "Code: ",
            "One-time password (OATH) for `ana':",
            "New password:",
            "OTP password",
            "PIN",
        ];
        for words in others {
            assert!(!is_password(words), "{words}");
        }
    }
}
