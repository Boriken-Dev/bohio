use super::*;

fn told(endpoints: &[&str]) -> Option<Announced> {
    announced(&Served {
        id: "sha256:0123ABCD".to_owned(),
        endpoints: endpoints.iter().map(|&at| at.to_owned()).collect(),
        announced_as: None,
        not_announced: None,
    })
}

#[test]
fn only_a_place_that_other_computers_reach_is_announced() {
    assert_eq!(told(&["pipe://bohio-app"]), None);
    assert_eq!(told(&["tcp://127.0.0.1:7630", "tcp://[::1]:7630"]), None);
    let what = told(&["pipe://bohio-app", "tcp://0.0.0.0:7630"]).expect("it is announced");
    assert_eq!(what.at.port(), 7630);
    assert_eq!(what.service, "_bohio._tcp");
    assert_eq!(
        (what.name.as_str(), what.host.as_str()),
        ("Boh\u{ed}o 23ABCD", "bohio-23abcd")
    );
    assert_eq!(what.id.as_deref(), Some("sha256:0123ABCD"));
}
