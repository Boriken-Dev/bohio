// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The native desktop path (a `Desktop` offered as a `DesktopSource`) passes the desktop kind's contract suite over a
//! painted desktop.

#![forbid(unsafe_code)]

#[path = "../examples/support/painted.rs"]
mod painted;

use std::sync::Arc;

use bohio::access::DesktopOf;
use bohio::gui::Changes;
use bohio_api::contract::{ContractSettings, desktop};
use bohio_api::{DesktopSource as _, vocab};
use painted::Painted;

#[test]
fn one_that_tells_what_happens_passes_it_too() {
    let painted = Arc::new(Painted::new());
    painted.tell(Changes::default());
    let source = DesktopOf::new(Arc::clone(&painted) as Arc<dyn bohio::gui::Desktop>);
    desktop(&source, &ContractSettings::default());

    let session = source.open().expect("it opens");
    session.news(0).expect("every display whole");
    assert!(session.news(20).expect("nothing").is_empty());
    let mut rung = Changes::default();
    rung.bell = true;
    painted.tell(rung);
    let news = session.news(1000).expect("news");
    assert!(news.bell && news.changed.is_empty());
    let refused = session.resize("0", 10, 10).unwrap_err();
    assert!(refused.message().contains("cannot be changed"));
    let info = source.describe().expect("described");
    assert!(info.lacks(vocab::desktop::RESIZE) && !info.lacks(vocab::desktop::NEWS));
}

#[test]
fn the_painted_desktop_passes_the_contract_suite() {
    let painted = Arc::new(Painted::new());
    let source = DesktopOf::new(Arc::clone(&painted) as Arc<dyn bohio::gui::Desktop>);
    desktop(&source, &ContractSettings::default());
    // What the suite did to the desktop it did through the kind: a pointer move arrived and the clipboard was put
    // back as it was.
    assert!(
        !painted.log().is_empty(),
        "the suite's pointer move reached the desktop"
    );
    assert_eq!(
        painted.clipboard(),
        "",
        "the suite left the clipboard as it found it"
    );
}
