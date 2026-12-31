//! A shell or a program on this computer.

use std::collections::BTreeMap;

use bohio::access::Native;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{EnvVar, ProgramSpec, SourceInfo, TerminalOpen};
use bohio_api::{Terminal, TerminalSource};

/// What is started on this computer. Every key is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(crate = ::bohio_api::guatiao)]
pub struct LocalConfig {
    /// The folder it starts in; the person's own when absent.
    #[schema(title = "Folder")]
    pub folder: Option<String>,
    /// The program, by its name or its whole path; the person's shell when absent.
    #[schema(title = "Program")]
    pub program: Option<String>,
    /// What the program is given, one argument each.
    #[map(default)]
    #[schema(title = "Arguments")]
    pub arguments: Vec<String>,
    /// Variables it starts with, beside those of the app.
    #[map(default)]
    #[schema(title = "Environment", advanced)]
    pub env: BTreeMap<String, String>,
}

/// This computer's own terminal.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "local-shell",
    name = "local-shell",
    crate = ::bohio_api::guatiao,
    config = LocalConfig
)]
pub struct Local {
    config: LocalConfig,
    native: Native,
}

impl TryFrom<LocalConfig> for Local {
    type Error = ProviderError;

    fn try_from(config: LocalConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            config,
            native: Native::default(),
        })
    }
}

impl TerminalSource for Local {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        TerminalSource::describe(&self.native)
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let mut open = request;
        open.path = std::env::var("PATH").ok();
        open.cwd = open
            .cwd
            .or_else(|| self.config.folder.clone())
            .or_else(|| std::env::home_dir().and_then(|home| Some(home.to_str()?.to_owned())));
        if !cfg!(windows) && open.env.iter().all(|one| one.name != "TERM") {
            open.env.push(EnvVar {
                name: "TERM".to_owned(),
                value: Some("xterm-256color".to_owned()),
            });
        }
        let env = self.config.env.iter().map(|(name, value)| EnvVar {
            name: name.clone(),
            value: Some(value.clone()),
        });
        open.env.extend(env);
        if open.program.is_some() {
            return TerminalSource::open(&self.native, open);
        }
        let programs = match &self.config.program {
            Some(program) => vec![program.clone()],
            None => shells(),
        };
        let mut missing = ProviderError::new(
            Status::GUATIAO_ERR_NOT_FOUND,
            "this computer has no shell that is known here",
        );
        for program in programs {
            let mut argv = vec![program];
            argv.extend(self.config.arguments.iter().cloned());
            open.program = Some(ProgramSpec {
                argv,
                ..ProgramSpec::default()
            });
            match TerminalSource::open(&self.native, open.clone()) {
                Err(why) if why.status == Status::GUATIAO_ERR_NOT_FOUND => missing = why,
                opened => return opened,
            }
        }
        Err(missing)
    }
}

/// The person's shell, and what is there without one, the best first.
fn shells() -> Vec<String> {
    if cfg!(windows) {
        return ["pwsh", "powershell", "cmd"].map(str::to_owned).into();
    }
    let own = std::env::var("SHELL").ok().filter(|own| !own.is_empty());
    own.into_iter().chain(["sh".to_owned()]).collect()
}

bohio_api::guatiao::local_providers!(
    id = "bohio-local",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Local]
);
