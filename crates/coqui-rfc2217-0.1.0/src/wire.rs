//! RFC 2217's value tables: what a data-bit count, a parity mode or a
//! stop-bit count *is* as a byte on this wire.
//!
//! SET-DATASIZE, SET-PARITY and SET-STOPSIZE each carry a single byte from
//! a table defined in the RFC's own text, and each NOTIFY-* reply carries
//! one back. The tables live here, in this crate, and deliberately not on
//! the enums themselves: the enums are `coqui-serial`'s general serial
//! vocabulary, while these numbers are one Telnet option's byte format. A
//! `DataBits` means the same thing to a local UART, which has no notion of
//! a wire code at all.
//!
//! Free functions rather than a trait. Rust's orphan rule would permit
//! either — a *local* trait may be implemented for a foreign type — but
//! the tables are closed, defined for exactly these three types, and every
//! caller names a concrete one (SET-DATASIZE takes a `DataBits`,
//! SET-PARITY a `Parity`, each with its own command byte). There is no
//! generic call site for a trait to serve, so a trait would buy an
//! extensibility nobody uses and cost every consumer an import they can
//! forget: a missing `use` on a trait method reads as "this crate does not
//! have it" rather than "you did not import it".

use coqui_serial::{DataBits, Parity, StopBits};

/// RFC 2217 SET-DATASIZE: the value *is* the bit count, 5..=8.
pub fn data_bits_to_wire(bits: DataBits) -> u8 {
    match bits {
        DataBits::Five => 5,
        DataBits::Six => 6,
        DataBits::Seven => 7,
        DataBits::Eight => 8,
    }
}

/// The reverse. `None` for 0 ("request the current value") and for
/// anything outside the table — a peer that answers with a number this
/// crate cannot name is reported as unknown rather than rounded to the
/// nearest legal value.
pub fn data_bits_from_wire(value: u8) -> Option<DataBits> {
    Some(match value {
        5 => DataBits::Five,
        6 => DataBits::Six,
        7 => DataBits::Seven,
        8 => DataBits::Eight,
        _ => return None,
    })
}

/// RFC 2217 SET-PARITY: 1=NONE, 2=ODD, 3=EVEN, 4=MARK, 5=SPACE.
pub fn parity_to_wire(parity: Parity) -> u8 {
    match parity {
        Parity::None => 1,
        Parity::Odd => 2,
        Parity::Even => 3,
        Parity::Mark => 4,
        Parity::Space => 5,
    }
}

/// The reverse; `None` for 0 (a query) and anything unregistered.
pub fn parity_from_wire(value: u8) -> Option<Parity> {
    Some(match value {
        1 => Parity::None,
        2 => Parity::Odd,
        3 => Parity::Even,
        4 => Parity::Mark,
        5 => Parity::Space,
        _ => return None,
    })
}

/// RFC 2217 SET-STOPSIZE: 1=one, 2=two, 3=one-and-a-half. Note that the
/// code for 1.5 sorts *after* two, so this is a table and not an
/// arithmetic conversion.
pub fn stop_bits_to_wire(stop: StopBits) -> u8 {
    match stop {
        StopBits::One => 1,
        StopBits::Two => 2,
        StopBits::OnePointFive => 3,
    }
}

/// The reverse; `None` for 0 (a query) and anything unregistered.
pub fn stop_bits_from_wire(value: u8) -> Option<StopBits> {
    Some(match value {
        1 => StopBits::One,
        2 => StopBits::Two,
        3 => StopBits::OnePointFive,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expectations here are literal numbers read out of RFC 2217's
    /// own tables, not values obtained by calling the encoder — a
    /// round-trip through this crate's own code would pass with the table
    /// wrong in both directions at once, which is exactly the bug that
    /// survives to meet a real access server.
    #[test]
    fn the_rfc_2217_value_tables_match_the_rfc() {
        assert_eq!(data_bits_to_wire(DataBits::Five), 5);
        assert_eq!(data_bits_to_wire(DataBits::Eight), 8);

        assert_eq!(parity_to_wire(Parity::None), 1);
        assert_eq!(parity_to_wire(Parity::Odd), 2);
        assert_eq!(parity_to_wire(Parity::Even), 3);
        assert_eq!(parity_to_wire(Parity::Mark), 4);
        assert_eq!(parity_to_wire(Parity::Space), 5);

        assert_eq!(stop_bits_to_wire(StopBits::One), 1);
        assert_eq!(stop_bits_to_wire(StopBits::Two), 2);
        // The one that is not arithmetic: 1.5 stop bits is code 3, after
        // two, not between one and two.
        assert_eq!(stop_bits_to_wire(StopBits::OnePointFive), 3);
    }

    #[test]
    fn decoding_a_wire_value_is_the_inverse_of_encoding_it() {
        for bits in [DataBits::Five, DataBits::Six, DataBits::Seven, DataBits::Eight] {
            assert_eq!(data_bits_from_wire(data_bits_to_wire(bits)), Some(bits));
        }
        for parity in [
            Parity::None,
            Parity::Odd,
            Parity::Even,
            Parity::Mark,
            Parity::Space,
        ] {
            assert_eq!(parity_from_wire(parity_to_wire(parity)), Some(parity));
        }
        for stop in [StopBits::One, StopBits::Two, StopBits::OnePointFive] {
            assert_eq!(stop_bits_from_wire(stop_bits_to_wire(stop)), Some(stop));
        }
    }

    /// RFC 2217 reserves 0 in each table for "tell me the current value"
    /// rather than a setting, and a peer may answer with a code from a
    /// later revision of the registry. Neither is a value this crate can
    /// name, and guessing at one would be worse than saying so.
    #[test]
    fn a_value_outside_the_table_decodes_to_nothing_rather_than_a_guess() {
        assert_eq!(data_bits_from_wire(0), None);
        assert_eq!(data_bits_from_wire(9), None);
        assert_eq!(parity_from_wire(0), None);
        assert_eq!(parity_from_wire(6), None);
        assert_eq!(stop_bits_from_wire(0), None);
        assert_eq!(stop_bits_from_wire(4), None);
    }
}
