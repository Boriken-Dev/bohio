//! What this program opens by itself, and the settings each takes.

use guatiao::ToValue;
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

use crate::{Failure, Format, World, list, text};

#[derive(ToValue)]
struct Listed {
    protocols: Vec<Row>,
}

#[derive(ToValue)]
struct Row {
    scheme: String,
    screen: bool,
    terminal: bool,
    /// Absent where no address has a port.
    port: Option<u16>,
    in_the_clear: bool,
}

pub(crate) fn protocols(format: Format, world: &mut World<'_>) -> Result<u8, Failure> {
    let rows = bohio_app::protocols().protocols.into_iter();
    let rows: Vec<Row> = rows
        .map(|protocol| Row {
            port: bohio_app::usual_port(&protocol.scheme),
            scheme: protocol.scheme,
            screen: protocol.screen,
            terminal: protocol.terminal,
            in_the_clear: protocol.in_the_clear,
        })
        .collect();
    match format {
        Format::Json => list::write_json(&mut *world.out, &Listed { protocols: rows })?,
        Format::Text => {
            let heads = ["SCHEME", "SHOWS", "PORT", "IN THE CLEAR"];
            let mut table = vec![heads.map(str::to_owned).to_vec()];
            table.extend(rows.iter().map(|row| {
                let shows = match (row.screen, row.terminal) {
                    (true, true) => "either",
                    (true, false) => "screen",
                    _ => "terminal",
                };
                vec![
                    row.scheme.clone(),
                    shows.to_owned(),
                    row.port.map(|port| port.to_string()).unwrap_or_default(),
                    if row.in_the_clear { "yes" } else { "" }.to_owned(),
                ]
            }));
            write!(world.out, "{}", text::table(&table))?;
        }
    }
    Ok(0)
}

/// The JSON Schema of what the app's form asks for a connection of `scheme`: no secret, and nothing the address says.
pub(crate) fn schema(scheme: &str, world: &mut World<'_>) -> Result<u8, Failure> {
    let forms = bohio_app::forms().map_err(Failure::failed)?;
    let Some(form) = forms.settings.get(scheme) else {
        let known: Vec<&str> = forms.settings.keys().map(String::as_str).collect();
        return Err(Failure::usage(format!(
            "there is no protocol {}; there are {}",
            text::clean(scheme),
            known.join(", ")
        )));
    };
    let json =
        json::to_string_pretty(&form.schema, Presentation::new()).map_err(Failure::failed)?;
    writeln!(world.out, "{json}")?;
    Ok(0)
}
