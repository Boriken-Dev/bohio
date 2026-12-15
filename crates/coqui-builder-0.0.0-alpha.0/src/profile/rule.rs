// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! [`Rule`]: one [`Expect`] and what is asked to be done with a value outside it.

use super::Expect;
use crate::report::Response;

/// An [`Expect`] and the [`Response`] its profile asks for when a value is outside it.
///
/// The response is data of the profile, so a person's profile says which rules only report
/// and which refuse; a check labels each finding with it and the application acts on the
/// label. A rule made from an `Expect` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    expect: Expect,
    on_unmet: Response,
}

impl Rule {
    /// A rule that reports a value outside `expect`.
    pub fn new(expect: Expect) -> Rule {
        Rule {
            expect,
            on_unmet: Response::Report,
        }
    }

    /// This rule with `on_unmet` as the response to a value outside it.
    #[must_use]
    pub fn responding(mut self, on_unmet: Response) -> Rule {
        self.on_unmet = on_unmet;
        self
    }

    /// This rule asking to refuse a value outside it.
    #[must_use]
    pub fn refusing(self) -> Rule {
        self.responding(Response::Refuse)
    }

    /// What is expected.
    pub fn expect(&self) -> &Expect {
        &self.expect
    }

    /// What is asked to be done with a value outside the expectation.
    pub fn on_unmet(&self) -> Response {
        self.on_unmet
    }

    /// The expectation, dropping the response.
    pub fn into_expect(self) -> Expect {
        self.expect
    }
}

impl From<Expect> for Rule {
    fn from(expect: Expect) -> Rule {
        Rule::new(expect)
    }
}
