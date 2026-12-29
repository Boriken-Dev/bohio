//! What only a person can answer, put to them in words.

use batey_core::model::{Question, Reply};
use guatiao::Alloc;
use guatiao::schema::SchemaRef;
use guatiao::schema::validate::read_text;

use crate::{Ask, text};

/// What became of a question that was put.
pub(crate) enum Answer {
    Reply(Box<Reply>),
    /// The person gave up, on the question and on what asked it.
    GaveUp,
}

/// What `question` asks, for when it cannot be put to anybody.
pub(crate) fn said(question: &Question) -> String {
    let mut words = question.title.clone();
    if let Some(identity) = &question.identity {
        words = format!(
            "{words}: whether to trust {} by its {} key {}",
            identity.machine, identity.algorithm, identity.fingerprint
        );
    } else {
        match (&question.account, &question.machine) {
            (Some(account), Some(machine)) => words = format!("{words} ({account} on {machine})"),
            (None, Some(machine)) => words = format!("{words} ({machine})"),
            _ => {}
        }
    }
    text::clean(&words)
}

/// Puts `question` to the person. `keepable` says an answer can be kept, and `vaults` where a password can be.
pub(crate) fn put(
    ask: &mut dyn Ask,
    question: &Question,
    keepable: bool,
    vaults: &[String],
) -> Answer {
    tell(ask, question);
    let answered = match (&question.identity, &question.schema) {
        (Some(identity), _) => trust(ask, &identity.fingerprint, keepable),
        (None, Some(schema)) => fill(ask, schema, question.kind == "password", vaults),
        (None, None) => yes(ask),
    };
    match answered {
        Some(reply) => Answer::Reply(Box::new(reply)),
        None => Answer::GaveUp,
    }
}

fn tell(ask: &mut dyn Ask, question: &Question) {
    let mut words = vec![text::clean(&question.title)];
    if let Some(identity) = &question.identity {
        words.push(format!("  machine:     {}", text::clean(&identity.machine)));
        words.push(format!(
            "  {} key fingerprint: {}",
            text::clean(&identity.algorithm),
            text::clean(&identity.fingerprint)
        ));
        if let Some(shown) = &identity.shown {
            words.push(format!("  shown as:    {}", text::clean(shown)));
        }
    } else {
        let of = [
            ("machine", &question.machine),
            ("account", &question.account),
            ("key", &question.key),
        ];
        for (name, value) in of {
            if let Some(value) = value {
                words.push(format!("  {name}: {}", text::clean(value)));
            }
        }
    }
    words.extend(question.detail.as_deref().map(text::lines));
    if let Some(said) = &question.said {
        words.push("The machine says:".to_owned());
        words.push(text::lines(said));
    }
    if question.again {
        words.push("The last answer was not taken.".to_owned());
    }
    ask.tell(&words.join("\n"));
}

/// Whether the machine that showed `fingerprint` is the one meant.
fn trust(ask: &mut dyn Ask, fingerprint: &str, keepable: bool) -> Option<Reply> {
    let prompt = if keepable {
        "Trust it? yes (always), once, no [no]: "
    } else {
        "Trust it this time? yes, no [no]: "
    };
    let said = ask.line(prompt, false)?.trim().to_lowercase();
    Some(match said.as_str() {
        "yes" | "y" => Reply::trusting(fingerprint, keepable),
        "once" | "o" => Reply::trusting(fingerprint, false),
        _ => Reply::declined(),
    })
}

fn yes(ask: &mut dyn Ask) -> Option<Reply> {
    let said = ask.line("Go on? yes, no [no]: ", false)?;
    Some(match said.trim().to_lowercase().as_str() {
        "yes" | "y" => Reply::filled([]),
        _ => Reply::declined(),
    })
}

/// Each field of `schema`, and for a password where to keep it.
fn fill(
    ask: &mut dyn Ask,
    schema: &guatiao::Value,
    password: bool,
    vaults: &[String],
) -> Option<Reply> {
    let Some(schema) = SchemaRef::new(schema) else {
        ask.tell("What it asks for does not read.");
        return Some(Reply::declined());
    };
    let mut values = Vec::new();
    for field in schema.fields() {
        let title = Some(field.title()).filter(|title| !title.is_empty());
        let prompt = format!("{}: ", text::clean(title.unwrap_or(field.key())));
        let typed = ask.line(&prompt, field.is_sensitive())?;
        if typed.is_empty() && !field.is_required() {
            continue;
        }
        match read_text(field, &typed, Alloc::rust()) {
            Ok(value) => values.push((field.key().to_owned(), value)),
            Err(_) => {
                ask.tell("That is not what is asked for.");
                return Some(Reply::declined());
            }
        }
    }
    let mut reply = Reply::filled(values);
    if password && !vaults.is_empty() {
        let names: Vec<String> = vaults.iter().map(|name| text::clean(name)).collect();
        let prompt = format!("Keep it in which vault? {}, or nothing: ", names.join(", "));
        // Giving up here keeps nothing; the password was typed to get in.
        let vault = ask.line(&prompt, false).unwrap_or_default();
        let vault = vault.trim();
        if vaults.iter().any(|name| name == vault) {
            reply = reply.kept_in(vault);
        } else if !vault.is_empty() {
            ask.tell("There is no such vault, so it is not kept.");
        }
    }
    Some(reply)
}
