//! The server's power, through its management controller. Each call is a session of its own, so none is left open
//! between them.

use core::time::Duration;
use std::time::Instant;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{PowerState, SourceInfo};
use bohio_api::{Asker, vocab};

use crate::asking::{failure, signed_in};
use crate::protocol::{Chassis, Error, Session};
use crate::{Controller, refuse};

/// How long a switch on or off is watched before it is answered as not done yet.
const SETTLE: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_millis(200);

pub(crate) fn describe() -> SourceInfo {
    SourceInfo::new(
        "ipmi",
        &[
            vocab::power::STATUS,
            vocab::power::ON,
            vocab::power::OFF,
            vocab::power::SOFT_OFF,
            vocab::power::CYCLE,
            vocab::power::RESET,
        ],
        &[vocab::power::NMI],
    )
}

fn connect(controller: &Controller) -> Result<Session, ProviderError> {
    if controller.user.is_none() || controller.password.is_none() {
        return Err(refuse(
            "the power source asks nobody: its settings name the user and the password",
        ));
    }
    signed_in(controller, &Asker::into_object(Nobody), |access| {
        Session::connect(&controller.host, controller.port, access, controller.timing)
    })
}

fn word(powered: bool) -> String {
    let word = if powered {
        vocab::power_state::ON
    } else {
        vocab::power_state::OFF
    };
    word.to_owned()
}

pub(crate) fn state(controller: &Controller) -> Result<PowerState, ProviderError> {
    let session = connect(controller)?;
    let powered = session.powered();
    session.close();
    let powered = powered.map_err(|why| failure(&controller.name(), why))?;
    Ok(PowerState {
        state: word(powered),
        done: true,
    })
}

/// The chassis's state once it is `wanted`, watched for up to `limit`, else what it was last.
fn watch(session: &Session, wanted: bool, limit: Duration) -> Result<bool, Error> {
    let until = Instant::now() + limit;
    loop {
        let powered = session.powered()?;
        if powered == wanted || Instant::now() >= until {
            return Ok(powered);
        }
        std::thread::sleep(AGAIN);
    }
}

pub(crate) fn act(controller: &Controller, action: &str) -> Result<PowerState, ProviderError> {
    // What the chassis is told, the state that means it is done, and how long that is watched for. A system told to
    // shut down takes its own time, and a cycle or a reset ends as it began.
    let (order, wanted, limit) = match action {
        vocab::power::ON => (Chassis::On, true, SETTLE),
        vocab::power::OFF => (Chassis::Off, false, SETTLE),
        vocab::power::SOFT_OFF => (Chassis::SoftOff, false, Duration::ZERO),
        vocab::power::CYCLE => (Chassis::Cycle, true, Duration::ZERO),
        vocab::power::RESET => (Chassis::Reset, true, Duration::ZERO),
        vocab::power::STATUS => return state(controller),
        vocab::power::NMI => {
            return Err(ProviderError::unsupported(
                "no interrupt is sent through IPMI here",
            ));
        }
        _ => return Err(refuse("not an action on the power")),
    };
    let session = connect(controller)?;
    let ordered = session.chassis(order);
    // Once the order was taken, a state that cannot be read is unknown, and no failure of the order.
    let powered = ordered.map(|()| watch(&session, wanted, limit));
    session.close();
    let powered = powered.map_err(|why| failure(&controller.name(), why))?;
    Ok(match powered {
        Ok(powered) => PowerState {
            state: word(powered),
            done: powered == wanted,
        },
        Err(_) => PowerState {
            state: vocab::power_state::UNKNOWN.to_owned(),
            done: false,
        },
    })
}
