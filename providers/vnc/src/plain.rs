//! The way to a VNC server: the login, as often as it takes, with what the person answers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::DesktopOpen;
use bohio_api::{Asker, unavailable};
use coqui_vnc::{Answer, Client, Error, Host, LoginOptions, Options, Question, SignIn, Trust};
use tokio::net::TcpStream;

use crate::asking::Asking;
use crate::far::Far;
use crate::session::{LOGINS, Session, Way, machine_at, within};
use crate::{Tls, VncConfig, refuse, sound};

/// What a person signs in with, as the settings say it.
pub(crate) fn sign_in(word: &str) -> Result<SignIn, ProviderError> {
    match word {
        "any" => Ok(SignIn::Any),
        "password" => Ok(SignIn::Password),
        "account" => Ok(SignIn::Account),
        _ => Err(refuse("sign_in is any, password or account")),
    }
}

/// How a VNC server is reached.
pub(crate) struct Plan {
    host: String,
    /// Where it connects: `connect_to`, or `host` and the port.
    dialled: (String, u16),
    machine: String,
    tls: Tls,
    shared: bool,
    quality: Option<u8>,
    sign_in: SignIn,
    exposed: bool,
    limit: Duration,
    asking: Arc<Asking>,
}

impl Plan {
    pub(crate) fn open(
        config: &VncConfig,
        tls: &Tls,
        request: &DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Session, ProviderError> {
        let machine = machine_at(&config.host, config.port);
        let limit = config.connect_timeout.get();
        let dialled = match &config.connect_to {
            Some(text) => bohio_api::connect_to(text)?,
            None => (config.host.clone(), config.port),
        };
        let plan = Self {
            host: config.host.clone(),
            dialled,
            machine: machine.clone(),
            tls: tls.clone(),
            shared: request.shared.unwrap_or(config.shared),
            quality: config.quality,
            sign_in: sign_in(&config.sign_in)?,
            exposed: config.exposed_login,
            limit,
            asking: Arc::new(Asking::new(
                asker,
                &machine,
                config.fingerprint.as_deref(),
                config.user.as_deref(),
                config.password.as_ref(),
            )),
        };
        Session::open(plan, &machine, limit, request)
    }

    /// Connects, again with another answer when the login was refused.
    async fn client(&self) -> Result<Client<TcpStream>, ProviderError> {
        let start = Instant::now();
        let mut logins = 0;
        let mut certificates = !matches!(self.tls, Tls::Off);
        // Why there is no encryption with a certificate, where that was tried.
        let mut without = None;
        loop {
            self.asking.begin();
            let stream = match within(&self.asking, self.limit, start, self.reach()).await {
                Some(Ok(stream)) => stream,
                Some(Err(why)) => return Err(unavailable(&format!("{}: {why}", self.machine))),
                None => {
                    let words = format!("{} did not answer in time", self.machine);
                    return Err(unavailable(&words));
                }
            };
            let once = self.once(stream, certificates);
            let why = match within(&self.asking, self.limit, start, once).await {
                Some(Ok(client)) if !self.asking.keyless() => return Ok(client),
                Some(Ok(_)) => Error::Declined,
                Some(Err(why)) => why,
                None => {
                    let words = format!("{} did not answer in time", self.machine);
                    return Err(unavailable(&words));
                }
            };
            if let Some(words) = self.asking.refused() {
                return Err(ProviderError::refused(&words));
            }
            let words = match &why {
                Error::LoginFailed(_) => why.to_string(),
                // Its encryption is one without a certificate, which is none here: it may let in without. One that
                // showed a certificate is not asked again for less.
                _ if matches!(self.tls, Tls::Auto) && certificates && !self.asking.proved() => {
                    certificates = false;
                    without = Some(why);
                    continue;
                }
                _ => {
                    let words = match without.as_ref().unwrap_or(&why) {
                        Error::NoCommonSecurity {
                            anonymous_tls: true,
                            ..
                        } => "its encryption is anonymous: it has no certificate".to_owned(),
                        other => other.to_string(),
                    };
                    return Err(unavailable(&format!("{}: {words}", self.machine)));
                }
            };
            logins += 1;
            if !self.asking.turned_down() || logins == LOGINS {
                return Err(ProviderError::refused(&format!(
                    "{}: {words}",
                    self.machine
                )));
            }
        }
    }

    async fn reach(&self) -> std::io::Result<TcpStream> {
        let (host, port) = &self.dialled;
        let stream = TcpStream::connect((host.as_str(), *port)).await?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    /// Logs in on `stream`, encrypted with a certificate where the server offers that and `certificates` allows it.
    async fn once(
        &self,
        stream: TcpStream,
        certificates: bool,
    ) -> Result<Client<TcpStream>, Error> {
        let tls = if certificates {
            coqui_vnc::Tls::Preferred(match &self.tls {
                Tls::Against(trust) => trust.clone(),
                _ => Trust::System,
            })
        } else {
            coqui_vnc::Tls::Never
        };
        let login = LoginOptions::new(self.host.as_str())
            .tls(tls)
            .shared(self.shared)
            .sign_in(self.sign_in)
            .exposed_password(self.exposed)
            .timeout(self.limit);
        let mut person = Person {
            asking: &self.asking,
        };
        let options = Options::new().sound(sound::format()).quality(self.quality);
        Client::connect(stream, login, options, &mut person).await
    }
}

/// Whoever opens, as the login asks them.
struct Person<'a> {
    asking: &'a Asking,
}

impl Host for Person<'_> {
    async fn answer(&mut self, question: &Question) -> Answer {
        let trusted = match question {
            Question::Certificate {
                certificates,
                problem,
            } => certificates.first().is_some_and(|certificate| {
                self.asking
                    .trusts_certificate(certificate, problem.as_deref())
            }),
            Question::ServerKey { key, fingerprint } => self.asking.trusts_key(key, fingerprint),
            Question::Credentials { username, .. } => {
                return self
                    .asking
                    .credentials(*username)
                    .map_or(Answer::Decline, Answer::LogIn);
            }
            _ => false,
        };
        if trusted {
            Answer::Trust
        } else {
            Answer::Decline
        }
    }

    fn accepted(&mut self) {
        self.asking.accepted();
    }
}

impl Way for Plan {
    async fn connect(&self) -> Result<Far, ProviderError> {
        self.client().await.map(Far::Vnc)
    }

    fn patience(&self) -> Duration {
        self.asking.patience()
    }
}
