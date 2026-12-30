// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The body of a sealed message over HTTP (MS-WSMV 2.2.9.1): a part that says how long the message is, and a part that
//! holds the length of the signature, the signature and the sealed bytes.

use crate::errors::Failure;

/// How the sign-in that seals the messages is named in them (MS-WSMV 2.2.9.1.1).
const PROTOCOL: &str = "application/HTTP-SPNEGO-session-encrypted";
const BOUNDARY: &str = "Encrypted Boundary";

/// The `Content-Type` of a sealed request.
pub(crate) fn content_type() -> String {
    format!("multipart/encrypted;protocol=\"{PROTOCOL}\";boundary=\"{BOUNDARY}\"")
}

/// A message taken apart: how long it is once opened, its signature and its sealed bytes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Sealed<'a> {
    pub length: usize,
    pub signature: &'a [u8],
    pub data: &'a [u8],
}

/// The body that carries `data`, sealed with `signature`, of a message `length` bytes long.
pub(crate) fn wrap(sealed: &Sealed<'_>) -> Result<Vec<u8>, Failure> {
    let signature = u32::try_from(sealed.signature.len())
        .map_err(|_| Failure::Protocol("the signature of a message is too long".to_owned()))?;
    // No line break between the sealed bytes and the closing boundary: the server takes them as part of the message.
    let mut body = format!(
        "--{BOUNDARY}\r\n\tContent-Type: {PROTOCOL}\r\n\tOriginalContent: type=application/soap+xml;charset=UTF-8;\
         Length={}\r\n--{BOUNDARY}\r\n\tContent-Type: application/octet-stream\r\n",
        sealed.length
    )
    .into_bytes();
    body.extend_from_slice(&signature.to_le_bytes());
    body.extend_from_slice(sealed.signature);
    body.extend_from_slice(sealed.data);
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    Ok(body)
}

/// The next line of `rest` without its break and its indent, taken from it.
fn line<'a>(rest: &mut &'a [u8]) -> Option<&'a str> {
    let end = rest.windows(2).position(|pair| pair == b"\r\n")?;
    let text = std::str::from_utf8(&rest[..end]).ok()?;
    *rest = &rest[end + 2..];
    Some(text.trim_start())
}

/// The parts of a sealed body; anything else is refused.
pub(crate) fn unwrap(body: &[u8]) -> Result<Sealed<'_>, Failure> {
    parts(body)
        .ok_or_else(|| Failure::Protocol("the server's answer is not a sealed message".to_owned()))
}

fn parts(body: &[u8]) -> Option<Sealed<'_>> {
    let opening = format!("--{BOUNDARY}");
    let closing = format!("--{BOUNDARY}--");
    let mut rest = body;
    if line(&mut rest)? != opening {
        return None;
    }
    if line(&mut rest)?.strip_prefix("Content-Type:")?.trim() != PROTOCOL {
        return None;
    }
    let length = line(&mut rest)?
        .strip_prefix("OriginalContent:")?
        .rsplit_once("Length=")?
        .1
        .trim()
        .parse()
        .ok()?;
    if line(&mut rest)? != opening
        || line(&mut rest)?.strip_prefix("Content-Type:")?.trim() != "application/octet-stream"
    {
        return None;
    }
    let rest = rest.strip_suffix(b"\r\n").unwrap_or(rest);
    let rest = rest.strip_suffix(closing.as_bytes())?;
    let (size, rest) = rest.split_first_chunk::<4>()?;
    let size = usize::try_from(u32::from_le_bytes(*size)).ok()?;
    let (signature, data) = rest.split_at_checked(size)?;
    Some(Sealed {
        length,
        signature,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_laid_out_as_the_specification_writes_it() {
        let sealed = Sealed {
            length: 5,
            signature: &[1, 2, 3],
            data: b"\r\n--x",
        };
        let body = wrap(&sealed).unwrap();
        let mut want = b"--Encrypted Boundary\r\n\
\tContent-Type: application/HTTP-SPNEGO-session-encrypted\r\n\
\tOriginalContent: type=application/soap+xml;charset=UTF-8;Length=5\r\n\
--Encrypted Boundary\r\n\
\tContent-Type: application/octet-stream\r\n"
            .to_vec();
        want.extend_from_slice(&[3, 0, 0, 0, 1, 2, 3]);
        want.extend_from_slice(b"\r\n--x--Encrypted Boundary--\r\n");
        assert_eq!(body, want);
        assert_eq!(unwrap(&body).unwrap(), sealed);
    }

    #[test]
    fn what_is_not_a_sealed_body_is_refused() {
        let good = wrap(&Sealed {
            length: 1,
            signature: &[9],
            data: &[7],
        })
        .unwrap();
        for bad in [
            b"<s:Envelope/>".to_vec(),
            Vec::new(),
            good[..good.len() - 10].to_vec(),
            String::from_utf8_lossy(&good)
                .replace("SPNEGO", "CredSSP")
                .into_bytes(),
        ] {
            assert!(unwrap(&bad).is_err(), "{bad:?}");
        }
        // A signature longer than what follows.
        let mut long = good.clone();
        let at = long.windows(4).position(|w| w == [1, 0, 0, 0]).unwrap();
        long[at] = 200;
        assert!(unwrap(&long).is_err());
    }
}
