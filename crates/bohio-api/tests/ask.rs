// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Questions a provider asks, through the tables both sides use.
#![cfg(feature = "testing")]

use bohio_api::ask::{Asker, Identity, Nobody, Question, text};
use bohio_api::guatiao::schema::SchemaRef;
use bohio_api::guatiao::{FromValue, Map, ToValue, TryAsMut};
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::vocab::ask as word;

fn identity() -> Question {
    let identity = Identity::new("attic:22", "ssh-ed25519", "sha256:ab");
    Question::identity("Is this the machine?", identity)
}

#[test]
fn an_answer_comes_back_by_the_names_of_the_fields() {
    let (asker, seen) = FakeAsker::answering("me", |_| {
        FakeAnswer::Fills(vec![("password", "hunter2".to_owned())])
    });
    let question = Question::new(word::PASSWORD, "The password of root")
        .filling(&[("password", "Password", true)])
        .unwrap();
    let asked = asker.ask(question.clone()).unwrap();
    assert_eq!(asked.outcome(0).unwrap().as_deref(), Some(word::ANSWERED));
    let values = asked.values().unwrap();
    assert_eq!(text(&values, "password"), Some("hunter2"));
    assert_eq!(seen.asked(), [question]);
}

#[test]
fn a_secret_field_is_marked_in_the_schema_and_another_is_not() {
    let question = Question::new(word::PROMPTS, "attic asks")
        .filling(&[("0", "Name", false), ("1", "Code", true)])
        .unwrap();
    let text = guatiao_serde::text::json::to_string(
        &question.to_value().unwrap(),
        guatiao_serde::Presentation::new(),
    )
    .unwrap();
    assert_eq!(text.matches("x-sensitive").count(), 1, "{text}");
    assert!(text.contains("\"required\":[\"0\",\"1\"]"), "{text}");
}

#[test]
fn an_identity_is_trusted_by_its_own_fingerprint_and_by_nothing_else() {
    let question = identity();
    let mut values = Map::new();
    assert!(!question.trusts(&values), "an empty answer trusts nobody");
    values.set(Question::TRUSTED, true);
    assert!(!question.trusts(&values), "a yes is not a fingerprint");
    values.set(Question::TRUSTED, "sha256:cd");
    assert!(!question.trusts(&values));
    values.set(Question::TRUSTED, "sha256:ab");
    assert!(question.trusts(&values));
    assert!(!Question::new(word::PASSWORD, "").trusts(&values));
}

#[test]
fn with_nobody_there_a_question_ends_at_once() {
    let asker = Asker::into_object(Nobody);
    assert_eq!(asker.answered_by().unwrap(), word::NOBODY);
    let asked = asker.ask(identity()).unwrap();
    assert_eq!(
        asked.outcome(60_000).unwrap().as_deref(),
        Some(word::NOBODY)
    );
    assert!(asked.values().unwrap().is_empty());
}

#[test]
fn letting_go_of_a_question_withdraws_it() {
    let (asker, seen) = FakeAsker::answering("me", |_| FakeAnswer::Stands);
    let asked = asker.ask(identity()).unwrap();
    assert_eq!(asked.outcome(1).unwrap(), None);
    assert_eq!(seen.withdrawn(), 0);
    drop(asked);
    assert_eq!(seen.withdrawn(), 1);
}

#[test]
fn what_a_stranger_wrote_is_shown_without_its_tricks() {
    let mut stranger = Identity::new("attic\u{202e}:22", "ssh\u{1b}[2J", "sha256:ab");
    stranger.shown = Some("SHA256:\u{7}q".to_owned());
    let question = Question::identity("Is this\nthe machine?", stranger)
        .said(Some(format!(
            "Hello\r\n\u{1b}]0;x\u{7}{}",
            "a".repeat(9000)
        )))
        .filling(&[("title", "Pass\u{8}word\nfor bank", true)])
        .unwrap()
        .plain();
    let identity = question.identity.as_ref().unwrap();
    assert_eq!(identity.machine, "attic:22");
    assert_eq!(identity.algorithm, "ssh[2J");
    assert_eq!(identity.shown.as_deref(), Some("SHA256:q"));
    assert_eq!(question.title, "Is this the machine?");
    let said = question.said.as_ref().unwrap();
    assert!(said.starts_with("Hello\n]0;xaaa"), "{}", &said[..20]);
    assert_eq!(said.chars().count(), 4096);
    let schema = question.schema.as_ref().unwrap();
    let field = SchemaRef::new(schema).unwrap().find("title").unwrap();
    assert_eq!(field.title(), "Password for bank");
    assert!(field.is_sensitive());
}

#[test]
fn a_question_of_an_older_provider_lacks_only_what_it_did_not_know() {
    let mut value = Question::new(word::PASSWORD, "The password")
        .to_value()
        .unwrap();
    let map: &mut Map = TryAsMut::<Map>::try_as_mut(&mut value).unwrap();
    for name in ["machine", "account", "key", "again"] {
        map.remove(name);
    }
    let read = Question::from_value(&value).unwrap();
    assert_eq!(read, Question::new(word::PASSWORD, "The password"));
}
