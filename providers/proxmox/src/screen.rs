//! A machine's screen: VNC, which Proxmox carries over a WebSocket.

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Secret, ToValue};
use bohio_api::model::{DesktopOpen, SourceInfo};
use bohio_api::{Asker, DesktopSession, DesktopSource, unavailable, vocab};
use bohio_vnc::{Bytestream, open_over};
use coqui_syshttp::stream::TlsStream;

use crate::api::{Access, Api, Kind, ProxyAnswer, Right, sign_in};
use crate::socket;
use crate::{Cluster, Reach, checked_machine, not_configured, run};

/// The most one message of a screen holds.
const MESSAGE: usize = 16 * 1024 * 1024;

/// `[source.<name>]` of the screen of one machine. `host`, `node` and `vmid` are needed.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
pub struct ScreenConfig {
    /// The cluster.
    #[map(flatten)]
    #[schema(title = "Cluster")]
    pub cluster: Cluster,
    /// The node the machine is on.
    #[schema(title = "Node", destination)]
    pub node: String,
    /// The machine's number.
    #[schema(title = "Number", destination)]
    pub vmid: u32,
}

impl ScreenConfig {
    /// The settings of the screen of machine `vmid` on `node` of `cluster`.
    #[must_use]
    pub fn new(cluster: Cluster, node: &str, vmid: u32) -> Self {
        Self {
            cluster,
            node: node.to_owned(),
            vmid,
        }
    }
}

/// The screen of a virtual machine of a cluster.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    id = "proxmox-screen",
    name = "Proxmox VE screen",
    crate = ::bohio_api::guatiao,
    config = ScreenConfig
)]
pub struct Screen {
    config: Option<(Reach, String, u32)>,
}

impl TryFrom<ScreenConfig> for Screen {
    type Error = ProviderError;

    fn try_from(config: ScreenConfig) -> Result<Self, Self::Error> {
        checked_machine(&config.node, config.vmid)?;
        Ok(Self {
            config: Some((config.cluster.checked()?, config.node, config.vmid)),
        })
    }
}

impl DesktopSource for Screen {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        Ok(SourceInfo::new(
            "proxmox-screen",
            &[
                word::CAPTURE,
                word::INPUT,
                word::CLIPBOARD,
                word::NEWS,
                word::POINTER_PICTURE,
                word::RESIZE,
                word::REFRESH,
                word::ASKS,
            ],
            &[word::SOUND, word::LOCK_DETECTION, word::MULTI_DISPLAY],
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
        let (reach, node, vmid) = self.config.as_ref().ok_or_else(not_configured)?;
        let (node, vmid) = (node.clone(), *vmid);
        let machine = format!("machine {vmid} on {node} at {}", reach.machine());
        let (node_name, label) = (&node, &machine);
        let access = run(|| async move {
            let access = sign_in(reach, asker).await?;
            let (kind, guest) = Api::new(&access)?.find(node_name, vmid).await?;
            if kind == Kind::Lxc {
                return Err(ProviderError::unsupported(&format!(
                    "{vmid} is a container and has no screen: open its terminal"
                )));
            }
            if !guest.is_running() {
                return Err(unavailable(&format!("{label} is not running")));
            }
            Ok(access)
        })?;
        open_over(&machine, reach.limit, &request, connect(access, node, vmid))
    }
}

/// Fetches a ticket and uses it at once, for the one connection it is good for.
async fn connect(
    access: Access,
    node: String,
    vmid: u32,
) -> Result<(Bytestream<TlsStream>, Secret<String>), ProviderError> {
    let api = Api::new(&access)?;
    let number = vmid.to_string();
    let mut answer: ProxyAnswer = api
        .post(
            &["nodes", &node, "qemu", &number, "vncproxy"],
            "websocket=1",
            Right::Console,
        )
        .await?;
    let url = api.console(&node, Kind::Qemu, vmid, &answer)?;
    // VNC's password is the ticket where the answer names no other.
    let password = answer
        .password
        .take()
        .or_else(|| answer.ticket.take())
        .ok_or_else(|| unavailable("the node gave no password for the screen"))?;
    drop(answer);
    let socket = socket::open(&access, url, MESSAGE).await?;
    Ok((Bytestream::new(socket), password))
}
