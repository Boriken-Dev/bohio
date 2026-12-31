//! The way to a VNC server: the login, as often as it takes, with what the person answers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::DesktopOpen;
use bohio_api::{Asker, unavailable};
use coqui_vnc::{Answer, Client, Error, Host, LoginOptions, Options, Question, SignIn, Trust};
use tokio::net::TcpStream;

use crate::asking::Asking;
use crate::far::{Far, Wire};
use crate::session::{LOGINS, Session, Way, machine_at, within};
use crate::{Tls, VncConfig, refuse, sound, web};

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
    /// Where it is inside a WebSocket: the path of that.
    web: Option<String>,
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
            web: config.web_path.clone(),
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
    async fn client(&self) -> Result<Client<Wire>, ProviderError> {
        let start = Instant::now();
        let mut logins = 0;
        // A WebSocket has its encryption around it.
        let mut certificates = self.web.is_none() && !matches!(self.tls, Tls::Off);
        // Why there is no encryption with a certificate, where that was tried.
        let mut without = None;
        loop {
            self.asking.begin();
            let stream = match within(&self.asking, self.limit, start, self.reach()).await {
                Some(Ok(stream)) => stream,
                Some(Err(why)) => {
                    let refused = self.asking.refused();
                    return Err(refused.map_or(why, |words| ProviderError::refused(&words)));
                }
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

    async fn dial(&self) -> Result<TcpStream, ProviderError> {
        let (host, port) = &self.dialled;
        let stream = async {
            let stream = TcpStream::connect((host.as_str(), *port)).await?;
            stream.set_nodelay(true)?;
            std::io::Result::Ok(stream)
        };
        stream
            .await
            .map_err(|why| unavailable(&format!("{}: {why}", self.machine)))
    }

    /// The stream the server speaks on.
    async fn reach(&self) -> Result<Wire, ProviderError> {
        let Some(path) = &self.web else {
            return Ok(Box::new(self.dial().await?));
        };
        let request = web::request(&self.machine, path)?;
        let trust = match &self.tls {
            Tls::Off => {
                let stream = self.dial().await?;
                return Ok(Box::new(web::open(&self.machine, request, stream).await?));
            }
            Tls::Auto => Trust::System,
            Tls::Against(trust) => trust.clone(),
        };
        loop {
            let stream = self.dial().await?;
            let secured =
                web::secured(&self.asking, &self.machine, &self.host, &trust, stream).await?;
            if let Some(stream) = secured {
                return Ok(Box::new(web::open(&self.machine, request, stream).await?));
            }
        }
    }

    /// Whether the stream is encrypted, and to the server that is meant, before VNC begins.
    fn sealed(&self) -> bool {
        self.web.is_some() && !matches!(self.tls, Tls::Off)
    }

    /// Logs in on `stream`, encrypted with a certificate where the server offers that and `certificates` allows it.
    async fn once(&self, stream: Wire, certificates: bool) -> Result<Client<Wire>, Error> {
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
            sealed: self.sealed(),
        };
        let options = Options::new().sound(sound::format()).quality(self.quality);
        Client::connect(stream, login, options, &mut person).await
    }
}

/// Whoever opens, as the login asks them.
struct Person<'a> {
    asking: &'a Asking,
    sealed: bool,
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
            // What the machine is known by was the web server's certificate.
            Question::ServerKey { .. } if self.sealed => true,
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
        let client = self.client().await?;
        Ok(Far::Vnc {
            client,
            sealed: self.sealed(),
        })
    }

    fn patience(&self) -> Duration {
        self.asking.patience()
    }
}
