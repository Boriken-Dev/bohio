//! A peer asked through the host, where this program cannot connect by itself.

use core::time::Duration;

use guacara_api::error::{is_timed_out, is_unreachable};
use guacara_api::{Answer as _, Carried, Carry, Host, Outcome};
use zeroize::Zeroizing;

use crate::{ANSWER_WITHIN, Asks, Error, MAX_REQUEST, PeerId, Protocol};

/// The peer `peer` at `address`, asked through [`Host::carry`]: the host connects, by a key of its own.
pub struct Carrier<'a> {
    /// Who connects.
    pub host: &'a dyn Host,
    /// Where the peer listens.
    pub address: &'a str,
    /// Its id.
    pub peer: PeerId,
    /// The hash of its certificate there, or the authorities the host trusts.
    pub certificate: Option<&'a str>,
}

impl core::fmt::Debug for Carrier<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Carrier")
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

impl Asks for Carrier<'_> {
    fn request(
        &self,
        protocol: Protocol,
        message: &[u8],
        within: Option<Duration>,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        if message.is_empty() || message.len() > MAX_REQUEST {
            return Err(Error::Message {
                why: "it is empty or too long".to_owned(),
            });
        }
        let within = within.map_or(ANSWER_WITHIN, |within| within.min(ANSWER_WITHIN));
        let mut carry = Carry::new(
            self.address,
            self.peer.to_string(),
            protocol.name(),
            message,
        );
        carry.certificate = self.certificate.map(str::to_owned);
        carry.timeout_ms = Some(u64::try_from(within.as_millis()).unwrap_or(u64::MAX));
        let answer = self.host.carry(carry).map_err(|error| {
            if is_timed_out(&error) {
                Error::TimedOut
            } else if is_unreachable(&error) {
                Error::Unreachable {
                    why: error.message.to_string(),
                }
            } else {
                Error::Address {
                    why: error.message.to_string(),
                }
            }
        })?;
        let carried = Carried::from_answer(&answer).map_err(|_| Error::Message {
            why: "the host's answer could not be read".to_owned(),
        })?;
        match carried.outcome {
            Outcome::Done => Ok(Zeroizing::new(carried.message.expose().as_ref().to_vec())),
            _ => Err(Error::Refused {
                why: carried
                    .why
                    .unwrap_or_else(|| "it does not say why".to_owned()),
            }),
        }
    }
}
