// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The envelopes of WS-Management's remote shell (MS-WSMV) as a PowerShell session uses it, written and read.

use std::io;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer, XmlVersion};

use crate::errors::Failure;

const ENVELOPE: &str = "http://www.w3.org/2003/05/soap-envelope";
const ADDRESSING: &str = "http://schemas.xmlsoap.org/ws/2004/08/addressing";
const WSMAN: &str = "http://schemas.dmtf.org/wbem/wsman/1/wsman.xsd";
const WSMV: &str = "http://schemas.microsoft.com/wbem/wsman/1/wsman.xsd";
const SHELL: &str = "http://schemas.microsoft.com/wbem/wsman/1/windows/shell";
const ANONYMOUS: &str = "http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous";
const TRANSFER: &str = "http://schemas.xmlsoap.org/ws/2004/09/transfer";
/// The code that stops a PowerShell pipeline (MS-PSRP 2.2.2; spelled so).
pub(crate) const STOP: &str = "http://schemas.microsoft.com/powershell/signal/crtl_c";
/// The version of the remoting protocol the shell is opened with (MS-PSRP 2.2.2.1).
const PROTOCOL_VERSION: &str = "2.3";

/// What every request of a shell says about itself.
pub(crate) struct Head<'a> {
    pub to: &'a str,
    pub resource: &'a str,
    pub message: &'a str,
    pub session: &'a str,
    pub shell: Option<&'a str>,
    pub max_envelope: usize,
    pub timeout: Duration,
}

/// What a request asks.
pub(crate) enum Request<'a> {
    /// A shell named `shell`, opened with the first fragments of the runspace pool.
    Create {
        shell: &'a str,
        creation: &'a [u8],
    },
    /// A pipeline named `command`, with its first fragment.
    Command {
        command: &'a str,
        first: &'a [u8],
    },
    /// Bytes for the shell, or for a pipeline of it.
    Send {
        command: Option<&'a str>,
        data: &'a [u8],
    },
    /// What the shell, or a pipeline of it, has to say.
    Receive {
        command: Option<&'a str>,
    },
    Signal {
        command: &'a str,
        code: &'a str,
    },
    Delete,
}

impl Request<'_> {
    fn action(&self) -> String {
        match self {
            Self::Create { .. } => format!("{TRANSFER}/Create"),
            Self::Delete => format!("{TRANSFER}/Delete"),
            Self::Command { .. } => format!("{SHELL}/Command"),
            Self::Send { .. } => format!("{SHELL}/Send"),
            Self::Receive { .. } => format!("{SHELL}/Receive"),
            Self::Signal { .. } => format!("{SHELL}/Signal"),
        }
    }
}

type Out = Writer<Vec<u8>>;

fn text(out: &mut Out, name: &str, attributes: &[(&str, &str)], value: &str) -> io::Result<()> {
    let element = out
        .create_element(name)
        .with_attributes(attributes.iter().copied());
    element.write_text_content(BytesText::new(value))?;
    Ok(())
}

fn options(out: &mut Out, must: bool, name: &str, value: &str) -> io::Result<()> {
    let mut element = out.create_element("wsman:OptionSet");
    if must {
        element = element.with_attribute(("s:mustUnderstand", "true"));
    }
    element.write_inner_content(|out| {
        let mut attributes = vec![("Name", name)];
        if must {
            attributes.push(("MustComply", "true"));
        }
        text(out, "wsman:Option", &attributes, value)
    })?;
    Ok(())
}

fn header(out: &mut Out, head: &Head<'_>, request: &Request<'_>) -> io::Result<()> {
    const MUST: (&str, &str) = ("s:mustUnderstand", "true");
    text(out, "wsa:To", &[], head.to)?;
    text(out, "wsman:ResourceURI", &[MUST], head.resource)?;
    out.create_element("wsa:ReplyTo")
        .write_inner_content(|out| text(out, "wsa:Address", &[MUST], ANONYMOUS))?;
    text(out, "wsa:Action", &[MUST], &request.action())?;
    let envelope = head.max_envelope.to_string();
    text(out, "wsman:MaxEnvelopeSize", &[MUST], &envelope)?;
    text(out, "wsa:MessageID", &[], head.message)?;
    out.create_element("wsman:Locale")
        .with_attributes([("xml:lang", "en-US"), ("s:mustUnderstand", "false")])
        .write_empty()?;
    let timeout = format!("PT{:.3}S", head.timeout.as_secs_f64());
    text(out, "wsman:OperationTimeout", &[], &timeout)?;
    text(
        out,
        "wsmv:SessionId",
        &[("s:mustUnderstand", "false")],
        head.session,
    )?;
    if let Some(shell) = head.shell {
        out.create_element("wsman:SelectorSet")
            .write_inner_content(|out| {
                text(out, "wsman:Selector", &[("Name", "ShellId")], shell)
            })?;
    }
    match request {
        Request::Create { .. } => options(out, true, "protocolversion", PROTOCOL_VERSION)?,
        Request::Receive { .. } => {
            options(out, false, "WSMAN_CMDSHELL_OPTION_KEEPALIVE", "True")?;
        }
        _ => {}
    }
    Ok(())
}

fn body(out: &mut Out, request: &Request<'_>) -> io::Result<()> {
    match request {
        Request::Create { shell, creation } => {
            out.create_element("rsp:Shell")
                .with_attribute(("ShellId", *shell))
                .write_inner_content(|out| {
                    text(out, "rsp:InputStreams", &[], "stdin pr")?;
                    text(out, "rsp:OutputStreams", &[], "stdout")?;
                    text(
                        out,
                        "creationXml",
                        &[("xmlns", "http://schemas.microsoft.com/powershell")],
                        &STANDARD.encode(creation),
                    )
                })?;
        }
        Request::Command { command, first } => {
            out.create_element("rsp:CommandLine")
                .with_attribute(("CommandId", *command))
                .write_inner_content(|out| {
                    text(out, "rsp:Command", &[], "")?;
                    text(out, "rsp:Arguments", &[], &STANDARD.encode(first))
                })?;
        }
        Request::Send { command, data } => {
            out.create_element("rsp:Send").write_inner_content(|out| {
                let mut attributes = vec![("Name", "stdin")];
                if let Some(command) = command {
                    attributes.push(("CommandId", command));
                }
                text(out, "rsp:Stream", &attributes, &STANDARD.encode(data))
            })?;
        }
        Request::Receive { command } => {
            out.create_element("rsp:Receive")
                .write_inner_content(|out| {
                    let attributes: Vec<_> = command
                        .iter()
                        .map(|command| ("CommandId", *command))
                        .collect();
                    text(out, "rsp:DesiredStream", &attributes, "stdout")
                })?;
        }
        Request::Signal { command, code } => {
            out.create_element("rsp:Signal")
                .with_attribute(("CommandId", *command))
                .write_inner_content(|out| text(out, "rsp:Code", &[], code))?;
        }
        Request::Delete => {}
    }
    Ok(())
}

/// The envelope of `request`.
pub(crate) fn write(head: &Head<'_>, request: &Request<'_>) -> Result<Vec<u8>, Failure> {
    let mut out = Writer::new(Vec::new());
    out.create_element("s:Envelope")
        .with_attributes([
            ("xmlns:s", ENVELOPE),
            ("xmlns:wsa", ADDRESSING),
            ("xmlns:wsman", WSMAN),
            ("xmlns:wsmv", WSMV),
            ("xmlns:rsp", SHELL),
        ])
        .write_inner_content(|out| {
            out.create_element("s:Header")
                .write_inner_content(|out| header(out, head, request))?;
            out.create_element("s:Body")
                .write_inner_content(|out| body(out, request))?;
            Ok(())
        })
        .map_err(|why| Failure::Protocol(format!("a request could not be written: {why}")))?;
    Ok(out.into_inner())
}

/// What a response says, of the parts a session reads.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Answer {
    pub shell: Option<String>,
    pub command: Option<String>,
    /// The output streams' bytes, in order.
    pub data: Vec<u8>,
    /// Whether the pipeline the output is of has ended.
    pub done: bool,
    /// A fault's subcode (its code, without one) and reason.
    pub fault: Option<(String, String)>,
}

/// The element the reader is in.
#[derive(Default)]
struct Element {
    name: String,
    /// The `Name` of a `Selector`.
    selector: Option<String>,
    text: String,
}

fn bad(why: impl std::fmt::Display) -> Failure {
    Failure::Protocol(format!(
        "the server's answer is not XML that can be read: {why}"
    ))
}

fn attribute(start: &BytesStart<'_>, name: &str) -> Result<Option<String>, Failure> {
    let Some(found) = start.try_get_attribute(name).map_err(bad)? else {
        return Ok(None);
    };
    let value = found
        .normalized_value(XmlVersion::Implicit1_0)
        .map_err(bad)?;
    Ok(Some(value.into_owned()))
}

impl Answer {
    fn opened(&mut self, start: &BytesStart<'_>) -> Result<Element, Failure> {
        let element = Element {
            name: start.local_name().as_ref().to_owned(),
            selector: attribute(start, "Name")?,
            text: String::new(),
        };
        if element.name == "CommandState"
            && attribute(start, "State")?.is_some_and(|state| state.ends_with("/CommandState/Done"))
        {
            self.done = true;
        }
        Ok(element)
    }

    fn closed(&mut self, element: Element, parents: &[Element]) -> Result<(), Failure> {
        let text = element.text.trim();
        let inside = |name: &str| parents.iter().any(|parent| parent.name == name);
        match element.name.as_str() {
            "ShellId" if !text.is_empty() => self.shell = Some(text.to_owned()),
            "Selector" if element.selector.as_deref() == Some("ShellId") => {
                self.shell.get_or_insert_with(|| text.to_owned());
            }
            "CommandId" if !text.is_empty() => self.command = Some(text.to_owned()),
            "Stream" => {
                let text: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                let bytes = STANDARD.decode(text).map_err(bad)?;
                self.data.extend_from_slice(&bytes);
            }
            // The subcode follows the code and is the more exact of the two.
            "Value" if inside("Fault") => {
                let fault = self.fault.get_or_insert_default();
                text.clone_into(&mut fault.0);
            }
            "Text" | "Message" if inside("Fault") && !text.is_empty() => {
                let fault = self.fault.get_or_insert_default();
                if fault.1.is_empty() {
                    text.clone_into(&mut fault.1);
                }
            }
            "Fault" => {
                self.fault.get_or_insert_default();
            }
            _ => {}
        }
        Ok(())
    }
}

/// Reads a response.
pub(crate) fn read(xml: &[u8]) -> Result<Answer, Failure> {
    let xml = std::str::from_utf8(xml).map_err(bad)?;
    let mut reader = Reader::from_str(xml);
    let mut answer = Answer::default();
    let mut open: Vec<Element> = Vec::new();
    let mut envelope = false;
    loop {
        match reader.read_event().map_err(bad)? {
            Event::Start(start) => {
                let element = answer.opened(&start)?;
                envelope |= open.is_empty() && element.name == "Envelope";
                open.push(element);
            }
            Event::Empty(start) => {
                let element = answer.opened(&start)?;
                answer.closed(element, &open)?;
            }
            Event::End(_) => {
                let element = open.pop().ok_or_else(|| bad("an element ends twice"))?;
                answer.closed(element, &open)?;
            }
            Event::Text(part) => {
                if let Some(element) = open.last_mut() {
                    element.text.push_str(&part.xml10_content());
                }
            }
            Event::CData(part) => {
                if let Some(element) = open.last_mut() {
                    element.text.push_str(&part.xml10_content());
                }
            }
            Event::GeneralRef(part) => {
                let found = match part.resolve_char_ref().map_err(bad)? {
                    Some(found) => Some(found),
                    None => match &*part.xml10_content() {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ => None,
                    },
                };
                if let (Some(element), Some(found)) = (open.last_mut(), found) {
                    element.text.push(found);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !envelope || !open.is_empty() {
        return Err(bad("it is not a whole envelope"));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(shell: Option<&'static str>) -> Head<'static> {
        Head {
            to: "http://server.invalid:5985/wsman",
            resource: "http://schemas.microsoft.com/powershell/A&B",
            message: "uuid:1",
            session: "uuid:2",
            shell,
            max_envelope: 153_600,
            timeout: Duration::from_millis(20_500),
        }
    }

    fn written(shell: Option<&'static str>, request: &Request<'_>) -> String {
        String::from_utf8(write(&head(shell), request).unwrap()).unwrap()
    }

    #[test]
    fn a_shell_is_created_with_the_protocol_version_and_the_first_fragments() {
        let xml = written(
            None,
            &Request::Create {
                shell: "S",
                creation: b"abc",
            },
        );
        for part in [
            "<wsa:Action s:mustUnderstand=\"true\">http://schemas.xmlsoap.org/ws/2004/09/transfer/Create</wsa:Action>",
            "http://schemas.microsoft.com/powershell/A&amp;B",
            "<wsman:OperationTimeout>PT20.500S</wsman:OperationTimeout>",
            "<wsman:Option Name=\"protocolversion\" MustComply=\"true\">2.3</wsman:Option>",
            "<rsp:Shell ShellId=\"S\">",
            "<rsp:InputStreams>stdin pr</rsp:InputStreams>",
            ">YWJj</creationXml>",
        ] {
            assert!(xml.contains(part), "{part} in {xml}");
        }
        assert!(!xml.contains("SelectorSet"), "{xml}");
    }

    #[test]
    fn a_request_of_a_shell_selects_it_and_names_its_pipeline() {
        let xml = written(
            Some("S-1"),
            &Request::Send {
                command: Some("C"),
                data: &[0, 255],
            },
        );
        assert!(xml.contains("<wsman:Selector Name=\"ShellId\">S-1</wsman:Selector>"));
        assert!(xml.contains("<rsp:Stream Name=\"stdin\" CommandId=\"C\">AP8=</rsp:Stream>"));
        let xml = written(Some("S"), &Request::Receive { command: None });
        assert!(
            xml.contains("<rsp:DesiredStream>stdout</rsp:DesiredStream>"),
            "{xml}"
        );
        assert!(xml.contains("WSMAN_CMDSHELL_OPTION_KEEPALIVE"));
        let xml = written(
            Some("S"),
            &Request::Signal {
                command: "C",
                code: STOP,
            },
        );
        assert!(xml.contains(
            "<rsp:Code>http://schemas.microsoft.com/powershell/signal/crtl_c</rsp:Code>"
        ));
        // What was written reads back as XML.
        assert_eq!(read(xml.as_bytes()).unwrap().fault, None);
    }

    #[test]
    fn the_output_and_the_end_of_a_pipeline_are_read() {
        let xml = br#"<s:Envelope xmlns:s="e" xmlns:rsp="r"><s:Body><rsp:ReceiveResponse>
            <rsp:Stream Name="stdout" CommandId="C">AAE=</rsp:Stream><rsp:Stream Name="stdout">/w==</rsp:Stream>
            <rsp:CommandState CommandId="C" State="http://schemas.microsoft.com/wbem/wsman/1/windows/shell/CommandState/Done"/>
            </rsp:ReceiveResponse></s:Body></s:Envelope>"#;
        let answer = read(xml).unwrap();
        assert_eq!(answer.data, [0, 1, 255]);
        assert!(answer.done);
    }

    #[test]
    fn the_names_of_a_shell_and_a_pipeline_are_read() {
        let created = br#"<s:Envelope xmlns:s="e"><s:Body><w:SelectorSet xmlns:w="w">
            <w:Selector Name="ShellId">AB-1</w:Selector></w:SelectorSet></s:Body></s:Envelope>"#;
        assert_eq!(read(created).unwrap().shell.as_deref(), Some("AB-1"));
        let command = br#"<s:Envelope xmlns:s="e"><s:Body><r:CommandResponse xmlns:r="r">
            <r:CommandId>C-9</r:CommandId></r:CommandResponse></s:Body></s:Envelope>"#;
        assert_eq!(read(command).unwrap().command.as_deref(), Some("C-9"));
    }

    #[test]
    fn a_fault_is_read_with_its_subcode_and_reason() {
        let xml = br#"<s:Envelope xmlns:s="e"><s:Body><s:Fault><s:Code><s:Value>s:Receiver</s:Value>
            <s:Subcode><s:Value>w:TimedOut</s:Value></s:Subcode></s:Code>
            <s:Reason><s:Text xml:lang="en-US">too &quot;slow&quot;</s:Text></s:Reason></s:Fault></s:Body></s:Envelope>"#;
        let (code, reason) = read(xml).unwrap().fault.unwrap();
        assert_eq!(code, "w:TimedOut");
        assert_eq!(reason, "too \"slow\"");
    }

    #[test]
    fn what_is_not_a_whole_envelope_is_refused() {
        for xml in [
            &b"<html></html>"[..],
            b"<s:Envelope xmlns:s='e'><s:Body>",
            b"\xff",
        ] {
            assert!(read(xml).is_err(), "{xml:?}");
        }
    }
}
