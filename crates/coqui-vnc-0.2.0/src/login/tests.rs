//! Logins against servers played here.

use coqui_sslcontext::{Identity, ServerTls};
use rustls::ServerConnection;

use super::rsa_aes::server::Server;
use super::*;
use crate::connection::Connection;
use crate::{Options, PixelFormat};

const V3_8: &[u8] = b"RFB 003.008\n";
const OK: &[u8] = &[0; 4];

fn desktop() -> Vec<u8> {
    let mut bytes = vec![0, 4, 0, 2];
    PixelFormat::RGBX.write(&mut bytes);
    bytes.extend(b"\0\0\0\x04desk");
    bytes
}

fn who() -> Credentials {
    Credentials::new("somebody", "secret")
}

fn options() -> LoginOptions {
    LoginOptions::new("desk.example")
}

/// A login that has received these, one after another. They are also given byte by byte, with the same outcome.
fn after(options: LoginOptions, received: &[&[u8]]) -> Result<Login, Error> {
    let mut whole = Login::new(options.clone());
    let mut cut = Login::new(options);
    for bytes in received {
        for byte in *bytes {
            let _ = cut.receive(&[*byte]);
        }
        whole.receive(bytes)?;
    }
    assert_eq!(whole.output, cut.output);
    assert_eq!(whole.question(), cut.question());
    Ok(whole)
}

#[test]
fn every_version_goes_its_own_way() {
    // None is answered with a result only from 3.8 on; 3.3 lets the server choose.
    let cases: [(&[u8], &[u8], &[u8]); 5] = [
        (b"RFB 003.003\n", &[0, 0, 0, 1], b"RFB 003.003\n\x01"),
        (b"RFB 003.005\n", &[0, 0, 0, 1], b"RFB 003.003\n\x01"),
        (b"RFB 003.007\n", &[1, 1], b"RFB 003.007\n\x01\x01"),
        (
            b"RFB 003.889\n",
            &[1, 1, 0, 0, 0, 0],
            b"RFB 003.008\n\x01\x01",
        ),
        (
            b"RFB 005.000\n",
            &[1, 1, 0, 0, 0, 0],
            b"RFB 003.008\n\x01\x01",
        ),
    ];
    for (version, security, sent) in cases {
        let mut login = after(options(), &[version, security, &desktop()]).unwrap();
        assert!(login.is_done());
        assert_eq!(login.take_output(), sent);
        let connection = Connection::new(login, Options::new()).unwrap();
        assert_eq!(connection.session().name(), "desk");
    }
    assert!(after(options(), &[b"HTTP/1.1 400"]).is_err());
}

#[test]
fn a_password_is_asked_for_and_sent() {
    let challenge = [9; 16];
    let mut login = after(options(), &[V3_8, &[2, 1, 2], &challenge]).unwrap();
    let question = Question::Credentials {
        username: false,
        protected: false,
    };
    assert_eq!(login.question(), Some(&question));
    login.log_in(&who()).unwrap();
    let mut expected = [V3_8, &[2]].concat();
    expected.extend(password::answer(challenge, "secret"));
    assert_eq!(login.take_output(), expected);
    login.receive(&[OK, &desktop()].concat()).unwrap();
    assert!(login.is_done());
}

#[test]
fn a_refusal_carries_its_reason() {
    let refused = after(options(), &[V3_8, &[0], b"\0\0\0\x05busy\n"]);
    assert!(matches!(refused, Err(Error::Refused(Some(why))) if why == "busy"));

    let failed = |version: &[u8], after_password: &[u8]| {
        let mut login = after(options(), &[version, &[1, 2], &[0; 16]]).unwrap();
        login.log_in(&who()).unwrap();
        match login.receive(after_password) {
            Ok(()) => login.closed(),
            Err(error) => error,
        }
    };
    let reason = b"\0\0\0\x01\0\0\0\x02no";
    assert!(matches!(failed(V3_8, reason), Error::LoginFailed(Some(why)) if why == "no"));
    assert!(matches!(
        failed(V3_8, &reason[..4]),
        Error::LoginFailed(None)
    ));
    let old = failed(b"RFB 003.007\n", &reason[..4]);
    assert!(matches!(old, Error::LoginFailed(None)));
    assert!(matches!(failed(V3_8, &[]), Error::Closed));
}

#[test]
fn the_best_security_is_chosen_whatever_the_order() {
    let without_tls = options().tls(Tls::Never);
    for offered in [[2, 30, 5, 129, 19, 1], [1, 19, 129, 5, 30, 2]] {
        assert_eq!(options().choose(&offered).unwrap(), 19);
        assert_eq!(without_tls.choose(&offered).unwrap(), 129);
        assert_eq!(without_tls.choose(&offered[..1]).unwrap(), offered[0]);
    }
    assert_eq!(without_tls.choose(&[1, 2]).unwrap(), 2);
    let required = options().tls(Tls::Required(Trust::System));
    assert!(required.choose(&[2, 129]).is_err());

    // The broken login is taken only by who asks for it, and only for want of anything else.
    assert!(options().choose(&[113, 77]).is_err());
    assert_eq!(
        options().exposed_password(true).choose(&[113]).unwrap(),
        113
    );
    assert_eq!(
        options().exposed_password(true).choose(&[113, 2]).unwrap(),
        2
    );
}

#[test]
fn a_person_may_choose_what_to_log_in_with() {
    // As macOS offers them.
    let mac = [30, 33, 36, 35, 2];
    let with = |sign_in| options().sign_in(sign_in);
    assert_eq!(with(SignIn::Any).choose(&mac).unwrap(), 30);
    assert_eq!(with(SignIn::Password).choose(&mac).unwrap(), 2);
    assert_eq!(with(SignIn::Account).choose(&mac).unwrap(), 30);
    assert!(with(SignIn::Account).choose(&[2]).is_err());
    assert!(with(SignIn::Password).choose(&[30]).is_err());
    assert_eq!(with(SignIn::Account).choose(&[2, 1]).unwrap(), 1);
}

#[test]
fn a_login_without_encryption_is_taken_only_by_who_asks_for_it() {
    let kinds = [&[1][..], &256_u32.to_be_bytes()].concat();
    let received: [&[u8]; 5] = [V3_8, &[1, 19], &[0, 2], &[0], &kinds];
    assert!(after(options(), &received).is_err());
    for tls in [Tls::Never, Tls::default()] {
        let exposed = options().tls(tls).exposed_password(true);
        let mut login = after(exposed, &received).unwrap();
        let asked = Question::Credentials {
            username: true,
            protected: false,
        };
        assert_eq!(login.question(), Some(&asked));
        login.take_output();
        login.log_in(&who()).unwrap();
        assert_eq!(login.take_output(), b"\0\0\0\x08\0\0\0\x06somebodysecret");
        login.receive(OK).unwrap();
        login.receive(&desktop()).unwrap();
        assert!(login.is_done());
    }
}

#[test]
fn anonymous_tls_is_told_apart() {
    let kinds = [&[1][..], &258_u32.to_be_bytes()].concat();
    let refused = after(options(), &[V3_8, &[2, 19, 2], &[0, 2], &[0], &kinds]);
    assert!(matches!(
        refused,
        Err(Error::NoCommonSecurity { anonymous_tls: true, offered }) if offered == [258]
    ));
    // The same server may have an ordinary login in the same list.
    let kinds = [&[2][..], &258_u32.to_be_bytes(), &2_u32.to_be_bytes()].concat();
    let login = after(
        options(),
        &[V3_8, &[2, 19, 2], &[0, 2], &[0], &kinds, &[0; 16]],
    );
    assert!(login.unwrap().question().is_some());
}

/// Gives each side what the other has sent.
fn trade(login: &mut Login, server: &mut ServerConnection) -> Result<(), Error> {
    loop {
        let sent = login.take_output();
        let mut rest = sent.as_slice();
        while !rest.is_empty() {
            server.read_tls(&mut rest).unwrap();
            server.process_new_packets().unwrap();
        }
        let mut answer = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut answer).unwrap();
        }
        if answer.is_empty() {
            return Ok(());
        }
        for piece in answer.chunks(100) {
            login.receive(piece)?;
        }
    }
}

#[test]
fn tls_shows_its_certificate_before_the_password_is_asked_for() {
    use std::io::{Read as _, Write as _};

    let made = rcgen::generate_simple_self_signed(["desk.example".to_owned()]).unwrap();
    let key = made.signing_key.serialize_der();
    let identity = Identity::from_der([made.cert.der()], &key).unwrap();
    let config = ServerTls::builder(identity)
        .build()
        .unwrap()
        .server_config();

    let authorities = Trust::Roots(vec![made.cert.der().clone()]);
    for (trust, name, problem) in [
        (authorities.clone(), "desk.example", None),
        (
            authorities,
            "other.example",
            Some("it was issued to another name"),
        ),
        (
            Trust::System,
            "desk.example",
            Some("no known authority vouches for it"),
        ),
    ] {
        let options = LoginOptions::new(name).tls(Tls::Required(trust));
        let kinds = [&[2][..], &262_u32.to_be_bytes(), &261_u32.to_be_bytes()].concat();
        let mut login = after(options, &[V3_8, &[1, 19], &[0, 2], &[0], &kinds]).unwrap();
        let sent = login.take_output();
        assert!(sent.ends_with(&261_u32.to_be_bytes()));

        login.receive(&[1]).unwrap();
        let mut server = ServerConnection::new(config.clone()).unwrap();
        trade(&mut login, &mut server).unwrap();
        let shown = Question::Certificate {
            certificates: vec![made.cert.der().to_vec()],
            problem: problem.map(str::to_owned),
        };
        assert_eq!(login.question(), Some(&shown));

        server.writer().write_all(&[5; 16]).unwrap();
        trade(&mut login, &mut server).unwrap();
        assert_eq!(login.question(), Some(&shown), "nothing goes on by itself");
        login.trust().unwrap();
        let question = Question::Credentials {
            username: false,
            protected: true,
        };
        assert_eq!(login.question(), Some(&question));
        login.log_in(&who()).unwrap();
        server
            .writer()
            .write_all(&[OK, &desktop()].concat())
            .unwrap();
        trade(&mut login, &mut server).unwrap();
        assert!(login.is_done());
        let mut received = vec![0; 17];
        server.reader().read_exact(&mut received).unwrap();
        assert_eq!(received[..16], password::answer([5; 16], "secret"));
        assert_eq!(received[16], 1, "the desktop is shared");
    }
}

#[test]
fn rsa_aes_goes_through_in_every_variant() {
    for (kind, long, whole) in [
        (5, false, true),
        (6, false, false),
        (129, true, true),
        (130, true, false),
    ] {
        for wanted in [1, 2] {
            let mut shown = Vec::new();
            let server = Server::new(Variant { long, whole }, &mut shown);
            let mut login = after(options(), &[V3_8, &[2, 2, kind], &shown]).unwrap();
            let Some(Question::ServerKey { key, fingerprint }) = login.question() else {
                panic!("no question about the key");
            };
            assert_eq!((key, fingerprint.len()), (&shown, 23));
            assert_eq!(login.take_output(), [V3_8, &[kind]].concat());

            login.trust().unwrap();
            let sent = login.take_output();
            let mut answer = Vec::new();
            let (channel, expected, ours) = server.agree(&mut Reader::new(&sent), &mut answer);
            let mut channel = Channel::Aes(Box::new(channel));
            // The hash and the wish arrive in one piece with the random number.
            channel.seal(&ours, &mut answer).unwrap();
            channel.seal(&[wanted], &mut answer).unwrap();
            login.receive(&answer).unwrap();
            let question = Question::Credentials {
                username: wanted == 1,
                protected: true,
            };
            assert_eq!(login.question(), Some(&question));

            login.log_in(&who()).unwrap();
            let mut received = Vec::new();
            let sent = login.take_output();
            channel.open(&sent, &mut received, &mut Vec::new()).unwrap();
            let username: &[u8] = if wanted == 1 { b"\x08somebody" } else { b"\0" };
            assert_eq!(received, [&expected, username, b"\x06secret"].concat());

            if !whole {
                channel = Channel::Plain;
            }
            let mut answer = Vec::new();
            channel.seal(OK, &mut answer).unwrap();
            channel.seal(&desktop(), &mut answer).unwrap();
            login.receive(&answer).unwrap();
            assert!(login.is_done());
            assert_eq!(login.is_encrypted(), whole);
        }
    }
}

#[test]
fn no_bytes_make_a_login_panic() {
    let mut state = 7_u64;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    };
    let kinds = [1, 2, 5, 6, 19, 30, 113, 129, 130];
    for round in 0..3000 {
        let mut login = Login::new(options().exposed_password(true));
        let kind = kinds[round % kinds.len()];
        login.receive(&[V3_8, &[1, kind]].concat()).unwrap();
        for _ in 0..6 {
            let mask = if noise() % 2 == 0 { 3 } else { 255 };
            let bytes: Vec<u8> = (0..noise()).map(|_| noise() & mask).collect();
            let gone_on = login.receive(&bytes).and_then(|()| match login.question() {
                Some(Question::Credentials { .. }) => login.log_in(&who()),
                // Making a key for each would take the whole time.
                _ => Ok(()),
            });
            if gone_on.is_err() {
                break;
            }
        }
    }
}
