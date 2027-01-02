use kyber_models::{NAMES, Roster};

const SHIPPED: &str = include_str!("../roster.yaml");

#[test]
fn shipped_roster_serves_daily_and_explains_the_other_two() {
    let r = Roster::parse(SHIPPED).unwrap();
    assert_eq!(r.names.keys().collect::<Vec<_>>(), NAMES);
    assert_eq!(
        r.names["kyber-daily"].backend.as_deref(),
        Some("http://127.0.0.1:8080/v1")
    );
    for name in ["kyber-heavy", "kyber-overnight"] {
        assert!(r.names[name].backend.is_none());
        assert!(r.names[name].unavailable.as_ref().unwrap().contains("rig"));
    }
}

#[test]
fn a_roster_that_would_misroute_is_refused() {
    let err = |text: String| Roster::parse(&text).unwrap_err().to_string();
    let missing = SHIPPED.split("  kyber-overnight:").next().unwrap().to_string();
    assert!(err(missing).contains("kyber-overnight"));
    assert!(err(format!("{SHIPPED}  kyber-typo:\n    unavailable: x\n")).contains("kyber-typo"));
    let both = format!("{SHIPPED}    backend: http://127.0.0.1:1/v1\n");
    assert!(err(both).contains("exactly one"));
    assert!(err(SHIPPED.replace("context:", "contxt:")).contains("contxt"));
}
