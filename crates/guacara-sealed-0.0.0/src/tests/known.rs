//! Known answers: the file's bytes from a fixed random sequence, and Argon2id against published vectors.

use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};

use super::{Scratch, fixed, restart};
use crate::crypto::derive_password;
use crate::format::Cost;
use crate::sealed::{NewSlot, create_with, open_with};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The file made from the fixed random sequence: a password slot, a key slot and a twelve-byte payload. A change to
/// the layout, a label, a cipher or a derivation changes these bytes.
const KNOWN_FILE: &str = concat!(
    "5345414c46494c45010001009b74a8516a89391beaa27e740c9fcb53240100000200000000000000020072000100010a",
    "70617373706872617365e132451fbe9a822c3cab16c93a1384c5200000000100000001000000c38ac9419078e53ea6b0",
    "8c368c48b8f3093db13cddec7e658b90590afcb4f7adc5da15835b0299aaec480c133f05e779a043a99f82e02db9e114",
    "efff155fb1652afc4d2fe0625bcc6400020002087265636f76657279ac85445a2b8d1ad8d79e0b102b6001db0df12518",
    "928a03a96a2fca0dd9f1f5ed4c63d27bd66a4954382d795e0c40fc1095e415e1a8043e39c99cd4e2556b3a4ca36bea61",
    "4c4856354827f3ffc470aa021e981c62b6e10931f82b533f7db7e5648475c66b43576a0c5a41d48e703df08280ea6c94",
    "6013ca227b4f4cdbf1825e9300332392bc2eb86910d5e17db59ed24016635cb4ab9df0a272384d0f7a1d52ee4f45f372",
    "ee5269f12502e4a8de357d371c000000772cee6ac5e43b91cce7381dc0be4238343b25b119b421a02cf020f0",
);

#[test]
fn a_file_made_from_fixed_randomness_has_known_bytes() {
    let scratch = Scratch::new("known");
    let path = scratch.file("known.sealed");
    restart();
    let mut sealed = create_with(
        &path,
        NewSlot::password("passphrase", b"known password"),
        fixed(),
    )
    .expect("made");
    sealed.add_key("recovery", &[0x11; 32]).expect("a key slot");
    sealed.write(b"known answer").expect("written");
    drop(sealed);
    let bytes = std::fs::read(&path).expect("read");
    assert_eq!(
        hex(&bytes),
        KNOWN_FILE,
        "the file's bytes changed: the format drifted"
    );

    let locked = open_with(&path, fixed()).expect("opened");
    let mut opened = locked
        .unlock_password(b"known password")
        .expect("the password opens it");
    assert_eq!(opened.read().expect("read").as_slice(), b"known answer");
    assert_eq!(opened.counter(), 2);
}

#[test]
fn argon2id_matches_the_reference_implementations_vector() {
    // The reference implementation's own test: Argon2id, version 0x13, t=2, m=2^16 KiB, p=1, "password", "somesalt".
    let cost = Cost {
        memory_kib: 1 << 16,
        iterations: 2,
        lanes: 1,
    };
    let key = derive_password(b"password", b"somesalt", cost).expect("derived");
    assert_eq!(
        hex(key.as_slice()),
        "09316115d5cf24ed5a15a31a3ba326e5cf32edc24702987c02b6566f61913cf7"
    );
}

#[test]
fn argon2id_matches_rfc_9106() {
    // RFC 9106, section 5.3: Argon2id, version 0x13, 32 KiB, 3 passes, 4 lanes, with a secret and associated data.
    let params = ParamsBuilder::new()
        .m_cost(32)
        .t_cost(3)
        .p_cost(4)
        .data(AssociatedData::new(&[0x04; 12]).expect("twelve bytes"))
        .output_len(32)
        .build()
        .expect("parameters");
    let argon2 = Argon2::new_with_secret(&[0x03; 8], Algorithm::Argon2id, Version::V0x13, params)
        .expect("a secret");
    let mut out = [0u8; 32];
    argon2
        .hash_password_into(&[0x01; 32], &[0x02; 16], &mut out)
        .expect("derived");
    assert_eq!(
        hex(&out),
        "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
    );
}
