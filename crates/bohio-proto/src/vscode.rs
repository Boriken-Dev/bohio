//! `bohio-vscode/1`: the VS Code server of the host, installed, started and reached through streams of the link.
//!
//! One stream is one operation, named by the open's [`Request`]:
//!
//! - [`Op::Prepare`]: the server of one commit is installed, or found installed. The host downloads it itself unless the
//!   request says it is offline or the download fails; it then answers [`State::Upload`], the client sends the archive as raw
//!   messages and finishes the stream, and the host checks the SHA-256 the request stated before anything is unpacked.
//! - [`Op::Start`]: the server is started on a loopback port with a connection token made by the host, or the one already
//!   running for that commit is found.
//! - [`Op::Connect`]: no answer; the stream is raw bytes both ways between the client and the server's port, one stream for
//!   each connection the editor makes. A refusal is the stream's own end, with its reason.
//!
//! Frames the host sends: `0x01` the [`Reply`] (CBOR), `0x05` an error (CBOR [`ErrorBody`]). The archive of an upload is
//! raw, untagged messages from the client.

use serde::{Deserialize, Serialize};

use crate::codec::{decode, encode};
use crate::error::{Error, ErrorBody};

/// What a stream asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Op {
    /// Install the server of a commit, or find it installed.
    Prepare,
    /// Start it, or find it running.
    Start,
    /// Pipe the stream to the running server.
    Connect,
}

/// The open's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// What is asked.
    pub op: Op,
    /// The commit of the client's build: the server must be the same one. Hexadecimal.
    pub commit: String,
    /// `stable` (default), `insiders` or `exploration`.
    #[serde(default = "default_quality")]
    pub quality: String,
    /// The host's operating system in the editor's spelling: `linux` (default), `darwin`, `alpine` or `win32`.
    #[serde(default = "default_platform")]
    pub platform: String,
    /// `x64` (default), `arm64` or `armhf`.
    #[serde(default = "default_arch")]
    pub arch: String,
    /// `vscode` (default) or `vscodium`.
    #[serde(default = "default_flavour")]
    pub flavour: String,
    /// Prepare: the address the host downloads the archive from, `http` or `https`. The default for `vscode` is Microsoft's
    /// update service; `vscodium` has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Prepare: the archive's SHA-256, lowercase hexadecimal. Checked when the host downloads it, and required to upload it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Prepare: do not download; ask for the archive at once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub offline: bool,
    /// Start: the person accepts the server's license terms.
    #[serde(default, skip_serializing_if = "is_false")]
    pub accept_license: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_quality() -> String {
    "stable".to_owned()
}

fn default_platform() -> String {
    "linux".to_owned()
}

fn default_arch() -> String {
    "x64".to_owned()
}

fn default_flavour() -> String {
    "vscode".to_owned()
}

impl Request {
    /// A request for `op` on `commit`, for the stable VS Code server of Linux on x64.
    #[must_use]
    pub fn new(op: Op, commit: &str) -> Self {
        Self {
            op,
            commit: commit.to_owned(),
            quality: default_quality(),
            platform: default_platform(),
            arch: default_arch(),
            flavour: default_flavour(),
            url: None,
            sha256: None,
            offline: false,
            accept_license: false,
        }
    }

    /// Every field that becomes part of a path or a command line is spelled narrowly, so a peer cannot name a folder or a flag.
    ///
    /// # Errors
    ///
    /// A sentence for a person naming the field that is not spelled so.
    pub fn validate(&self) -> Result<(), &'static str> {
        let word = |text: &str| {
            !text.is_empty()
                && text.len() <= 16
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        };
        if !(7..=64).contains(&self.commit.len())
            || !self.commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("the commit is not a hexadecimal commit id");
        }
        if !(word(&self.quality) && word(&self.platform) && word(&self.arch) && word(&self.flavour))
        {
            return Err(
                "the quality, platform, architecture or flavour is not a plain lowercase word",
            );
        }
        if let Some(sha256) = &self.sha256
            && !(sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err("the SHA-256 is not 64 hexadecimal digits");
        }
        if let Some(url) = &self.url
            && !(url.starts_with("https://") || url.starts_with("http://"))
        {
            return Err("the download address is not an http or https address");
        }
        Ok(())
    }

    /// The open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the request cannot be written.
    pub fn to_metadata(&self) -> Result<Vec<u8>, Error> {
        encode(self)
    }

    /// Reads a request from an open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the bytes are not a request.
    pub fn from_metadata(metadata: &[u8]) -> Result<Self, Error> {
        decode(metadata)
    }
}

/// What an operation came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    /// Prepare: the server was already installed.
    Present,
    /// Prepare: the server was installed by this operation.
    Installed,
    /// Prepare: the host could not or was told not to download; send the archive as raw messages and finish the stream. The
    /// answer after that is `Installed` or an error.
    Upload,
    /// Start: the server runs, and `port` and `token` say how to reach it.
    Started,
}

/// The host's answer, one message on the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// What came of it.
    pub state: State,
    /// Prepare, `Upload`: why the download did not do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Start: the loopback port the server listens on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Start: the connection token the editor passes to the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl Reply {
    /// An answer of `state` that carries nothing else.
    #[must_use]
    pub const fn of(state: State) -> Self {
        Self {
            state,
            why: None,
            port: None,
            token: None,
        }
    }
}

/// The host's one answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Answer {
    /// What came of the operation.
    Reply(Reply),
    /// The operation was refused or failed.
    Error(ErrorBody),
}

const REPLY: u8 = 0x01;
const ERROR: u8 = 0x05;

impl Answer {
    /// The frame as one stream message.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a CBOR body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let (tag, body) = match self {
            Self::Reply(body) => (REPLY, encode(body)?),
            Self::Error(body) => (ERROR, encode(body)?),
        };
        let mut frame = Vec::with_capacity(body.len() + 1);
        frame.push(tag);
        frame.extend_from_slice(&body);
        Ok(frame)
    }

    /// Reads the answer.
    ///
    /// # Errors
    ///
    /// [`Error::Short`] for an empty message, [`Error::Tag`] for a tag this version does not know, [`Error::Decode`] for a
    /// body that is not what its tag says.
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = frame.split_first().ok_or(Error::Short)?;
        match *tag {
            REPLY => decode(body).map(Self::Reply),
            ERROR => decode(body).map(Self::Error),
            other => Err(Error::Tag(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_no_path_or_flag() {
        let ok = Request::new(Op::Start, "b26542a094470aaf60ce086474e7ff20588b3d0f");
        assert!(ok.validate().is_ok());
        for commit in ["", "abc", "../../etc", "b26542a0 94470aaf60ce", "-x-x-x-x"] {
            assert!(
                Request::new(Op::Start, commit).validate().is_err(),
                "{commit}"
            );
        }
        for (field, value) in [
            ("quality", "../x"),
            ("flavour", "a b"),
            ("arch", "X64"),
            ("platform", ""),
        ] {
            let mut request = ok.clone();
            match field {
                "quality" => request.quality = value.to_owned(),
                "flavour" => request.flavour = value.to_owned(),
                "arch" => request.arch = value.to_owned(),
                _ => request.platform = value.to_owned(),
            }
            assert!(request.validate().is_err(), "{field}={value}");
        }
        let mut request = ok.clone();
        request.url = Some("file:///etc/passwd".to_owned());
        assert!(request.validate().is_err());
        request.url = Some("--output=/x".to_owned());
        assert!(request.validate().is_err());
        request.url = Some("https://example.org/a".to_owned());
        request.sha256 = Some("zz".to_owned());
        assert!(request.validate().is_err());
    }

    #[test]
    fn a_request_leaves_its_defaults_out_and_reads_them_back() {
        let request = Request::new(Op::Prepare, "b26542a094470aaf60ce086474e7ff20588b3d0f");
        let metadata = request.to_metadata().unwrap();
        assert_eq!(Request::from_metadata(&metadata).unwrap(), request);
        // `offline`, `url` and the rest are left out of the bytes when they hold nothing.
        assert!(
            !metadata.windows(7).any(|window| window == b"offline"),
            "{metadata:?}"
        );
    }

    #[test]
    fn an_answer_is_a_tag_and_a_body() {
        let reply = Answer::Reply(Reply {
            state: State::Started,
            why: None,
            port: Some(40123),
            token: Some("ab".repeat(24)),
        });
        let frame = reply.encode().unwrap();
        assert_eq!(frame[0], 0x01);
        assert_eq!(Answer::decode(&frame).unwrap(), reply);
        let error = Answer::Error(ErrorBody::new(crate::ErrorCode::Denied, "no"));
        let frame = error.encode().unwrap();
        assert_eq!(frame[0], 0x05);
        assert_eq!(Answer::decode(&frame).unwrap(), error);
        assert_eq!(Answer::decode(&[]), Err(Error::Short));
        assert_eq!(Answer::decode(&[0x7f]), Err(Error::Tag(0x7f)));
    }
}
