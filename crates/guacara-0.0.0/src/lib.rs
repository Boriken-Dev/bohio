#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;

mod agents;
mod ask;
mod cache;
#[cfg(feature = "config-file")]
mod config;
#[cfg(feature = "ssh-agent")]
mod confirm;
mod error;
#[cfg(feature = "http")]
mod fetch;
mod guacara;
mod hold;
#[cfg(not(target_family = "wasm"))]
mod host;
#[cfg(feature = "inject")]
pub mod inject;
#[cfg(feature = "installation")]
mod installation;
#[cfg(feature = "peers")]
mod may;
#[cfg(feature = "mcp")]
#[cfg_attr(docsrs, doc(cfg(feature = "mcp")))]
pub mod mcp;
#[cfg(feature = "near")]
#[cfg_attr(docsrs, doc(cfg(feature = "near")))]
pub mod near;
#[cfg(feature = "peers")]
#[cfg_attr(docsrs, doc(cfg(feature = "peers")))]
pub mod peers;
mod report;
mod resolve;
#[cfg(feature = "rest")]
#[cfg_attr(docsrs, doc(cfg(feature = "rest")))]
pub mod rest;
mod route;
#[cfg(feature = "serve")]
#[cfg_attr(docsrs, doc(cfg(feature = "serve")))]
pub mod serve;
mod settings;
#[cfg(feature = "share")]
mod share;
#[cfg(not(feature = "share"))]
#[path = "no_share.rs"]
mod share;
mod sign;
#[cfg(feature = "ssh-agent")]
#[cfg_attr(docsrs, doc(cfg(feature = "ssh-agent")))]
pub mod ssh_agent;
mod unlock;
pub mod view;
mod ways;

pub use agents::{AgentSettings, Denied, RunPolicy};
pub use ask::{Ask, Asked, Asker};
pub use cache::CacheState;
pub use error::Error;
#[cfg(feature = "http")]
#[cfg_attr(docsrs, doc(cfg(feature = "http")))]
pub use fetch::fetch_through;
pub use guacara::{Builder, Changes, Guacara, Library};
#[cfg(feature = "share")]
#[cfg_attr(docsrs, doc(cfg(feature = "share")))]
pub use guacara_link::{Identity, PeerId};
#[cfg(not(target_family = "wasm"))]
pub use host::ProcessHost;
pub use report::{InstanceInfo, Line, ProviderEntry, Report};
pub use resolve::field_of;
#[cfg(feature = "routes")]
#[cfg_attr(docsrs, doc(cfg(feature = "routes")))]
pub use route::RouteKind;
pub use settings::{
    Access, CacheFileSettings, CacheSettings, InstanceSettings, PeerSettings, ProgramSettings,
    RouteSettings, Rule, ServeSettings, Settings, SshAgentSettings,
};
#[cfg(feature = "sign")]
#[cfg_attr(docsrs, doc(cfg(feature = "sign")))]
pub use sign::KeyInfo;
pub use ways::Way;

pub use guacara_api;
