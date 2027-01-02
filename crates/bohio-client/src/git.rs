//! A git repository of a host: `bohio-git/1`.

use std::time::Duration;

use bohio_proto::git::GitRequest;
use bohio_proto::protocol;
use coqui_transport::Failure;

use crate::exec::{Event, Exec};
use crate::{Error, Open};

/// Has the host serve one of its repositories, and answers once its git runs: standard output and input then carry git's pack
/// protocol, and standard error what the host's git says to a person. A push to a repository that is not there makes it.
/// `timeout` bounds the wait for the host (`None` waits without limit).
///
/// # Errors
///
/// [`Error::Remote`] when the host refuses, with its reason (`git` not granted to this key, a path outside the folders of its
/// grant, no repository there), [`Error::Protocol`] when the request cannot be encoded, or whatever the link reports.
pub fn open(
    link: &dyn Open,
    request: &GitRequest,
    timeout: Option<Duration>,
) -> Result<Exec, Error> {
    let (stream, cause) = link.open_cause(protocol::GIT, &request.to_metadata()?)?;
    let exec = Exec::on(stream);
    match exec.next(timeout) {
        Ok(Some(Event::Started { .. })) => Ok(exec),
        Ok(_) => Err(crate::vscode::ended(&cause)),
        Err(Error::Closed | Error::Transport(Failure::Permission)) => {
            Err(crate::vscode::ended(&cause))
        }
        Err(error) => Err(error),
    }
}
