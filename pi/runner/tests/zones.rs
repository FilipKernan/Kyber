use std::path::Path;

use kyber_task::zones::{Zone, parse_zones, regions_broken, zone_of};
use serde_json::Value;

fn cases() -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/cases.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn parse() {
    let z = parse_zones(cases()["zones_yaml"].as_str().unwrap());
    assert_eq!(z.default, Zone::Delegate);
    assert_eq!(z.solution_options, "off");
    assert_eq!(z.rules.len(), 5);
}

#[test]
fn zone_of_cases() {
    let c = cases();
    let z = parse_zones(c["zones_yaml"].as_str().unwrap());
    for case in c["zone_cases"].as_array().unwrap() {
        let (path, want) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        assert_eq!(zone_of(&z, path).as_str(), want, "{path}");
    }
}

#[test]
fn example_file() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../zones.example.yaml")).unwrap();
    let z = parse_zones(&text);
    assert_eq!(zone_of(&z, "src/control/mpc.cpp"), Zone::Own);
    assert_eq!(zone_of(&z, "docs/x.md"), Zone::Delegate);
}

#[test]
fn region_cases() {
    let c = cases();
    let before = c["region_before"].as_str().unwrap();
    for case in c["region_cases"].as_array().unwrap() {
        let want: Vec<&str> = case["broken"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(regions_broken(before, case["after"].as_str().unwrap()), want);
    }
}
