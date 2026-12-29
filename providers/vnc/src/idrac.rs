//! The console of a server's iDRAC (Dell's management controller): a web login, a token that opens one console, and VNC in a
//! WebSocket with messages of the vendor's between.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Secret, ToValue};
use bohio_api::model::{DesktopOpen, SourceInfo};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, unavailable, vocab};
use coqui_idrac_console::{Console as Opened, Error, Session as WebSession, Trust, certificate};

use crate::asking::Asking;
use crate::far::Far;
use crate::session::{LOGINS, Session, Way, machine_at, within};
use crate::{Place, authorities, not_configured, refuse};

/// How long a console that did not open in time is waited for, to let go of it.
const LATE: Duration = Duration::from_secs(10);
/// How long the end of the web login may take.
const LOGOUT: Duration = Duration::from_secs(5);

/// `[source.<name>]` of an iDRAC. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct IdracConfig {
    /// The controller, not the server it manages: a name or an address.
    #[schema(title = "Address")]
    pub host: String,
    /// The TCP port of its web pages. Default `443`.
    #[map(default = 443)]
    #[schema(title = "Port")]
    pub port: u16,
    /// The account. It is asked for when it is not here.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The account's password. It is asked for when it or the account is not here, and when it was refused.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// What its certificate is checked against: `system`, the authorities this system trusts; `ca`, the ones in `ca_file`; `insecure`,
    /// nothing. One that does not hold is asked about: a controller comes with one of its own making. Default `system`.
    #[map(default = "system".to_owned())]
    #[schema(title = "Certificate check")]
    pub tls: String,
    /// The authorities of `tls = "ca"`: a PEM file.
    #[schema(title = "Authorities' file")]
    pub ca_file: Option<String>,
    /// The certificate the controller must have, as `sha256:HEX`. It is then trusted, and another one is refused.
    #[schema(title = "Fingerprint")]
    pub fingerprint: Option<String>,
    /// How long the connection may take, up to the first picture and without the time questions stand (`30s`; a bare number
    /// is seconds). Not zero. Default `30s`: a controller is slow.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

/// The console of a server, shown by its iDRAC. It has six at once, and one of them is taken until the session has said
/// goodbye.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    id = "idrac",
    name = "Dell iDRAC console",
    crate = ::bohio_api::guatiao,
    config = IdracConfig
)]
pub struct Idrac {
    config: Option<(IdracConfig, Trust)>,
}

impl TryFrom<IdracConfig> for Idrac {
    type Error = ProviderError;

    fn try_from(config: IdracConfig) -> Result<Self, Self::Error> {
        let own = Place {
            host: &config.host,
            port: config.port,
            limit: config.connect_timeout,
            tls: &config.tls,
            ca_file: config.ca_file.as_deref(),
            fingerprint: config.fingerprint.as_deref(),
        }
        .checked()?;
        let trust = own
            .or_else(|| authorities(&config.tls))
            .ok_or_else(|| refuse("tls is system, ca or insecure"))?;
        Ok(Self {
            config: Some((config, trust)),
        })
    }
}

impl DesktopSource for Idrac {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        Ok(SourceInfo::new(
            "idrac",
            &[
                word::CAPTURE,
                word::INPUT,
                word::NEWS,
                word::REFRESH,
                word::ASKS,
            ],
            &[
                word::CLIPBOARD,
                word::POINTER_PICTURE,
                word::RESIZE,
                word::LOCK_DETECTION,
                word::MULTI_DISPLAY,
            ],
        ))
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.open_with(DesktopOpen::default(), Asker::into_object(Nobody))
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let (config, trust) = self.config.as_ref().ok_or_else(not_configured)?;
        let machine = machine_at(&config.host, config.port);
        let limit = config.connect_timeout.get();
        let console = Console {
            host: config.host.clone(),
            port: config.port,
            machine: machine.clone(),
            trust: trust.clone(),
            limit,
            asking: Arc::new(Asking::new(
                asker,
                &machine,
                config.fingerprint.as_deref(),
                config.user.as_deref(),
                config.password.as_ref(),
            )),
        };
        Ok(Session::open(console, &machine, limit, &request)?.into_object())
    }
}

/// How a console is reached.
struct Console {
    host: String,
    port: u16,
    machine: String,
    trust: Trust,
    limit: Duration,
    asking: Arc<Asking>,
}

impl Console {
    fn gone(&self, why: impl std::fmt::Display) -> ProviderError {
        unavailable(&format!("{}: {why}", self.machine))
    }

    /// Finds out whether it is the machine that is meant, on a connection that carries nothing else: what is asked for
    /// next is a password. Answers what every later connection is held against.
    async fn known(&self) -> Result<Trust, ProviderError> {
        let shown = certificate(&self.host, self.port, &self.trust)
            .await
            .map_err(|why| self.gone(why))?;
        let problem = shown.problem.map(|problem| problem.to_string());
        let trusted = self
            .asking
            .trusts_certificate(&shown.certificate, problem.as_deref());
        match problem {
            _ if !trusted => Err(self.gone("its certificate is not trusted")),
            None if !matches!(self.trust, Trust::Disabled) => Ok(self.trust.clone()),
            _ => Ok(Trust::Certificate(shown.certificate)),
        }
    }

    async fn login(&self, trust: &Trust) -> Result<WebSession, ProviderError> {
        let mut logins = 0;
        loop {
            let who = self.asking.credentials(true).ok_or_else(|| {
                ProviderError::refused(&format!("{} wants a password", self.machine))
            })?;
            let login =
                WebSession::login(&self.host, self.port, &who.username, &who.password, trust);
            match login.await {
                Ok(session) => return Ok(session),
                Err(Error::Auth(_)) => {}
                Err(why) => return Err(self.gone(why)),
            }
            logins += 1;
            if !self.asking.turned_down() || logins == LOGINS {
                return Err(ProviderError::refused(&format!(
                    "{}: the controller refused the login",
                    self.machine
                )));
            }
        }
    }

    async fn console(&self, web: &WebSession) -> Result<Far, ProviderError> {
        // Each pair of tokens opens one console, once.
        let tokens = web.mint_console_tokens().await.map_err(|why| {
            self.gone(format!(
                "it gives no console: {why}. The console may be switched off, or not in its licence"
            ))
        })?;
        match Opened::connect(&self.host, web.cookie(), &tokens, web.trust()).await {
            Ok(console) => Ok(Far::Idrac(Box::new(console))),
            Err(why) => Err(self.gone(format!(
                "the console did not open: {why}. All six of its consoles may be taken"
            ))),
        }
    }

    fn late(&self) -> ProviderError {
        self.gone("it did not answer in time")
    }

    /// Opens the console within the time there is, counted from `start`.
    async fn in_time(&self, start: Instant, web: &WebSession) -> Result<Far, ProviderError> {
        let mut opening = std::pin::pin!(self.console(web));
        if let Some(console) = within(&self.asking, self.limit, start, opening.as_mut()).await {
            return console;
        }
        // It may have its console by now, which only a goodbye gives back.
        if let Ok(Ok(late)) = tokio::time::timeout(LATE, opening).await {
            late.close().await;
        }
        Err(self.late())
    }

    async fn reach(&self) -> Result<Far, ProviderError> {
        let start = Instant::now();
        let web = async {
            let trust = self.known().await?;
            self.login(&trust).await
        };
        let web = within(&self.asking, self.limit, start, web).await;
        let web = web.unwrap_or_else(|| Err(self.late()))?;
        let console = self.in_time(start, &web).await;
        // Whatever came of it, the login is needed no more, and there are few.
        let _ = tokio::time::timeout(LOGOUT, web.logout()).await;
        console
    }
}

impl Way for Console {
    async fn connect(&self) -> Result<Far, ProviderError> {
        self.asking.begin();
        self.reach().await.map_err(|why| {
            // What a person did not trust or answer is the reason, whatever broke for it.
            match self.asking.refused() {
                Some(words) => ProviderError::refused(&words),
                None => why,
            }
        })
    }
}
