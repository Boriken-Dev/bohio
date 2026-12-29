//! The machines that are trusted by their keys or certificates.

use crate::{Failure, Places, TrustedCommand, World, kept, text};

pub(crate) fn trusted(
    places: &Places,
    command: Option<&TrustedCommand>,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let collection = kept::existing(places)?;
    if let Some(TrustedCommand::Forget { machine }) = command {
        let none = || {
            let machine = text::clean(machine);
            Failure::usage(format!("no machine {machine} is trusted"))
        };
        let collection = collection.ok_or_else(none)?;
        let known = collection.all_trusted()?;
        if !known.iter().any(|each| each.machine == *machine) {
            return Err(none());
        }
        collection.forget(machine)?;
        let machine = text::clean(machine);
        writeln!(world.out, "{machine} is asked about the next time")?;
        return Ok(0);
    }
    let Some(collection) = collection else {
        writeln!(world.err, "{}", kept::NOTHING)?;
        return Ok(0);
    };
    let trusted = collection.all_trusted()?;
    if trusted.is_empty() {
        writeln!(world.err, "no machine is trusted")?;
        return Ok(0);
    }
    let heads = ["MACHINE", "KEY", "FINGERPRINT", "SINCE"];
    let mut table = vec![heads.map(str::to_owned).to_vec()];
    table.extend(trusted.iter().map(|each| {
        let since = each.at.to_string();
        [&each.machine, &each.algorithm, &each.fingerprint, &since]
            .map(|cell| text::clean(cell))
            .to_vec()
    }));
    write!(world.out, "{}", text::table(&table))?;
    Ok(0)
}
