// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `mdns` provider: its settings everywhere, and searches among announcements of the test's own on Linux, on the
//! loopback interface and a port nobody else uses. Listening on Windows makes its firewall ask the person at the screen.

use bohio_api::discovery::DiscoverySource;
use bohio_api::guatiao::Status;
use bohio_mdns::{Mdns, MdnsConfig, Service};

fn refused(edit: impl FnOnce(&mut MdnsConfig)) -> String {
    let mut config = MdnsConfig::default();
    edit(&mut config);
    let why = Mdns::try_from(config).unwrap_err();
    assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
    why.message().to_string()
}

fn service(announced: &str, scheme: &str) -> Service {
    Service {
        announced: announced.to_owned(),
        scheme: scheme.to_owned(),
        shows: None,
    }
}

#[test]
fn settings_that_mean_nothing_are_refused() {
    assert!(refused(|config| config.services.clear()).contains("services"));
    for announced in [
        "",
        "rfb",
        "_rfb",
        "_rfb._sctp",
        "_._tcp",
        "_a.b._tcp",
        "_far-too-long-a-name._tcp",
    ] {
        let why = refused(|config| config.services.push(service(announced, "vnc")));
        assert!(why.contains("_rfb._tcp"), "{announced}: {why}");
    }
    for scheme in ["", "1a", "vnc://", "v c"] {
        let why = refused(|config| config.services.push(service("_rfb._tcp", scheme)));
        assert!(why.contains("scheme"), "{scheme}: {why}");
    }
    assert!(refused(|config| config.port = 0).contains("port"));
    assert!(refused(|config| config.port = 65_536).contains("port"));
    assert!(refused(|config| config.listen = bohio_api::Interval::from_secs(0)).contains("listen"));
    let mut config = MdnsConfig::default();
    config.services.push(service("_sftp-ssh._tcp", "sftp"));
    assert!(
        Mdns::try_from(config)
            .unwrap()
            .describe()
            .unwrap()
            .available
    );
}

#[cfg(target_os = "linux")]
mod announced {
    use std::time::{Duration, Instant};

    use bohio_api::ask::{Asker, Nobody};
    use bohio_api::contract::{self, ContractSettings};
    use bohio_api::discovery::{DiscoverySource, SearchNews, SearchWanted};
    use bohio_api::{Interval, vocab};
    use bohio_mdns::{Announced, Announcement, Mdns, MdnsConfig};
    use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};

    const LIMIT: Duration = Duration::from_secs(30);

    fn source(port: u16) -> Mdns {
        Mdns::try_from(MdnsConfig {
            listen: Interval::from_secs(2),
            interface: Some("lo".to_owned()),
            port: port.into(),
            ..MdnsConfig::default()
        })
        .unwrap()
    }

    struct Announcer(ServiceDaemon);

    impl Announcer {
        fn new(port: u16) -> Self {
            let daemon = ServiceDaemon::new_with_port(port).unwrap();
            daemon.disable_interface(IfKind::All).unwrap();
            daemon.enable_interface("lo").unwrap();
            Self(daemon)
        }

        fn announce(&self, kind: &str, port: u16) -> String {
            let none: &[(&str, &str)] = &[];
            let service = ServiceInfo::new(
                &format!("{kind}.local."),
                "Attic Mac",
                "attic.local.",
                "127.0.0.1",
                port,
                none,
            )
            .unwrap();
            let fullname = service.get_fullname().to_owned();
            self.0.register(service).unwrap();
            fullname
        }
    }

    impl Drop for Announcer {
        fn drop(&mut self) {
            let _ = self.0.shutdown();
        }
    }

    #[test]
    fn what_this_program_announces_is_found_with_its_id_and_gone_once_it_is_dropped() {
        let port = 45_309;
        let at = "127.0.0.1:7630".parse().unwrap();
        let mut what = Announced::new("_bohio._tcp", "Boh\u{ed}o a1b2c3", "bohio-a1b2c3", at);
        what.id = Some("someone".to_owned());
        what.interface = Some("lo".to_owned());
        what.port = port;
        let announcement = Announcement::start(&what).unwrap();
        let mut wanted = SearchWanted::default();
        wanted.watch = true;
        let search = source(port).search(wanted, Nobody.into_object()).unwrap();
        let mut announcement = Some(announcement);
        let mut id = String::new();
        let until = Instant::now() + LIMIT;
        loop {
            assert!(Instant::now() < until);
            let news = search.next(200).unwrap();
            if let Some(found) = news.found.first()
                && announcement.take().is_some()
            {
                assert_eq!(found.name, "Boh\u{ed}o a1b2c3");
                assert_eq!(found.tags, ["id:someone"]);
                let ways: Vec<_> = found.ways.iter().map(|way| way.address.as_str()).collect();
                assert_eq!(
                    ways,
                    ["tcp://bohio-a1b2c3.local:7630", "tcp://127.0.0.1:7630"]
                );
                assert_eq!(
                    found.ways[0].shows.as_deref(),
                    Some(vocab::discovery::MACHINES)
                );
                id.clone_from(&found.id);
            }
            if !id.is_empty() && news.gone.contains(&id) {
                break;
            }
        }
    }

    #[test]
    fn a_search_that_finds_nothing_ends_as_every_search_does() {
        contract::discovery(&source(45_301), &ContractSettings::default());
    }

    #[test]
    fn a_machine_is_found_while_the_search_goes_on_and_told_when_it_leaves() {
        let announcer = Announcer::new(45_302);
        announcer.announce("_rfb._tcp", 5901);
        let search = source(45_302)
            .search(SearchWanted::watching(), Nobody.into_object())
            .unwrap();
        let until = |what: &str, seen: &dyn Fn(&SearchNews) -> bool| {
            let started = Instant::now();
            loop {
                let news = search.next(1_000).unwrap();
                assert_eq!(news.ended, None, "{what}");
                if seen(&news) {
                    return news;
                }
                assert!(started.elapsed() < LIMIT, "{what}");
            }
        };
        let news = until("the desktop", &|news| !news.found.is_empty());
        let found = &news.found[0];
        assert_eq!(found.name, "Attic Mac");
        assert_eq!(found.ways[0].address, "vnc://attic.local:5901");
        assert_eq!(
            found.ways[0].shows.as_deref(),
            Some(vocab::discovery::DESKTOP)
        );
        let id = found.id.clone();

        let ssh = announcer.announce("_ssh._tcp", 22);
        let news = until("the same machine with ssh", &|news| {
            news.found.iter().any(|found| {
                found
                    .ways
                    .iter()
                    .any(|way| way.address == "ssh://attic.local:22")
            })
        });
        assert!(news.found.iter().all(|found| found.id == id), "{news:?}");

        announcer.0.unregister(&ssh).unwrap();
        until("ssh is over", &|news| {
            news.found.iter().any(|found| {
                found.id == id && found.ways.iter().all(|way| way.address.starts_with("vnc:"))
            })
        });
        announcer
            .0
            .unregister("Attic Mac._rfb._tcp.local.")
            .unwrap();
        until("it is gone", &|news| news.gone.contains(&id));
    }

    #[test]
    fn a_search_that_does_not_watch_ends_and_keeps_its_time() {
        let announcer = Announcer::new(45_303);
        announcer.announce("_rfb._tcp", 5900);
        let started = Instant::now();
        let search = source(45_303)
            .search(SearchWanted::default().lasting(3_000), Nobody.into_object())
            .unwrap();
        let mut found = Vec::new();
        let ended = loop {
            let news = search.next(1_000).unwrap();
            found.extend(news.found);
            if let Some(ended) = news.ended {
                break ended;
            }
            assert!(started.elapsed() < LIMIT);
        };
        assert_eq!(ended.why, vocab::ending::EXITED);
        assert!(started.elapsed() >= Duration::from_secs(3));
        assert!(
            found.iter().any(|found| found.name == "Attic Mac"),
            "{found:?}"
        );
    }
}
